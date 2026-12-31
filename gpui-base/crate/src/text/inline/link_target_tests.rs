use std::{
    cell::RefCell,
    sync::{Arc, Mutex},
};

use gpui::{
    AppContext as _, Context, Entity, InteractiveElement as _, IntoElement, ParentElement as _,
    Render, ScrollHandle, SharedString, StatefulInteractiveElement as _, Styled as _, StyledText,
    TestApp, TestAppContext, TextAlign, TextStyle, VisualTestContext, Window, div, point, px, size,
};

use super::LinePositions;
use super::test_draw::in_prepaint;
use super::test_fonts::{BODY, WideMonoTextSystem};
use super::text_runs;
use crate::text::{TextView, TextViewState};

thread_local! {
    static MADE: RefCell<Vec<usize>> = const { RefCell::new(Vec::new()) };
}

pub(super) fn record(indices: impl Iterator<Item = usize>) {
    MADE.with_borrow_mut(|made| made.extend(indices));
}

const LINKS: usize = 500;

struct Root {
    text_view: Entity<TextViewState>,
    scroll: ScrollHandle,
    opened: Arc<Mutex<Vec<SharedString>>>,
}

impl Render for Root {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let opened = self.opened.clone();
        div()
            .id("scroll")
            .w(px(400.))
            .h(px(200.))
            .overflow_y_scroll()
            .track_scroll(&self.scroll)
            .child(
                TextView::new(&self.text_view).on_link_click(move |url, _, _, _| {
                    opened.lock().unwrap().push(url.clone());
                }),
            )
    }
}

fn many_links(
    cx: &mut TestAppContext,
) -> (
    Arc<Mutex<Vec<SharedString>>>,
    ScrollHandle,
    &mut VisualTestContext,
) {
    cx.update(crate::init);
    let text = (0..LINKS)
        .map(|n| format!("[link {n}](https://a.example/{n})"))
        .collect::<Vec<_>>()
        .join("\\\n");
    let opened = Arc::new(Mutex::new(Vec::new()));
    let scroll = ScrollHandle::new();
    let (kept, handle) = (opened.clone(), scroll.clone());
    let (_, cx) = cx.add_window_view(move |_, cx| Root {
        text_view: cx.new(|cx| TextViewState::markdown(&text, cx)),
        scroll: handle,
        opened: kept,
    });
    cx.run_until_parked();
    (opened, scroll, cx)
}

/// The links that got a target in one more frame.
fn made(cx: &mut VisualTestContext) -> Vec<usize> {
    MADE.take();
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
    MADE.take()
}

fn press_enter(cx: &mut VisualTestContext) {
    press_key(cx, "enter");
}

fn press_key(cx: &mut VisualTestContext, key: &'static str) {
    let keystroke =
        cx.update(|_, cx| gpui::Keystroke::parse_with_os(key, cx.platform_info().os).unwrap());
    cx.simulate_event(gpui::KeyDownEvent {
        keystroke: keystroke.clone(),
        is_held: false,
        prefer_character_input: false,
    });
    cx.simulate_event(gpui::KeyUpEvent { keystroke });
}

#[gpui::test]
fn only_links_near_the_view_get_targets(cx: &mut TestAppContext) {
    let (_, scroll, cx) = many_links(cx);
    let at_top = made(cx);
    assert!(at_top.len() < 100, "{} targets", at_top.len());
    assert!(at_top.starts_with(&[0, 1, 2, 3, 4, 5]));
    assert_eq!(at_top.last(), Some(&(LINKS - 1)));

    scroll.set_offset(point(px(0.), -scroll.max_offset().y / 2.));
    let halfway = made(cx);
    assert!(halfway.len() < 100, "{} targets", halfway.len());
    assert!(halfway.contains(&(LINKS / 2)));
    assert!(!halfway.contains(&1) && halfway.contains(&0));
}

#[gpui::test]
fn tab_reaches_every_link_in_order(cx: &mut TestAppContext) {
    let (opened, _, cx) = many_links(cx);
    let step = |cx: &mut VisualTestContext, forward: bool| {
        cx.update(|window, cx| {
            if forward {
                window.focus_next(cx)
            } else {
                window.focus_prev(cx)
            }
        });
        cx.run_until_parked();
        press_enter(cx);
        cx.run_until_parked();
        opened.lock().unwrap().pop().unwrap()
    };
    // Far past what is made for the view alone.
    for n in 0..150 {
        assert_eq!(step(cx, true), format!("https://a.example/{n}").as_str());
    }
    for n in (100..149).rev() {
        assert_eq!(step(cx, false), format!("https://a.example/{n}").as_str());
    }
}

#[gpui::test]
fn shift_tab_comes_in_at_the_last_link(cx: &mut TestAppContext) {
    let (opened, _, cx) = many_links(cx);
    for n in (LINKS - 40..LINKS).rev() {
        cx.update(|window, cx| window.focus_prev(cx));
        cx.run_until_parked();
        press_enter(cx);
        cx.run_until_parked();
        assert_eq!(
            opened.lock().unwrap().pop().unwrap(),
            format!("https://a.example/{n}").as_str()
        );
    }
}

struct Revealing(Entity<Root>);

impl Render for Revealing {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let scroll = self.0.read(cx).scroll.clone();
        crate::Scrollbar::bind_scroll_parent(
            div().child(self.0.clone()),
            std::rc::Rc::new(scroll),
            crate::ScrollbarAxis::Vertical,
        )
    }
}

#[gpui::test]
fn tab_scrolls_to_a_link_out_of_view(cx: &mut TestAppContext) {
    cx.update(crate::init);
    let text = (0..LINKS)
        .map(|n| format!("[link {n}](https://a.example/{n})"))
        .collect::<Vec<_>>()
        .join("\\\n");
    let scroll = ScrollHandle::new();
    let handle = scroll.clone();
    let (_, cx) = cx.add_window_view(move |window, cx| {
        let view = cx.new(|cx| Root {
            text_view: cx.new(|cx| TextViewState::markdown(&text, cx)),
            scroll: handle,
            opened: Arc::default(),
        });
        let view = cx.new(|_| Revealing(view));
        crate::Root::new(view, window, cx)
    });
    cx.update(|window, _| window.activate_window());
    cx.run_until_parked();
    let max = scroll.max_offset().y;
    let line = (max + px(200.)) / LINKS as f32;
    for _ in 0..30 {
        press_key(cx, "tab");
    }
    // The thirtieth link is within the view.
    let top = -scroll.offset().y;
    assert!(
        top <= line * 29. && line * 30. <= top + px(201.),
        "scrolled to {top}"
    );
    for _ in 0..29 {
        press_key(cx, "shift-tab");
    }
    assert!(-scroll.offset().y < line, "back at {}", scroll.offset().y);
    // Back past the first is the last, at the end.
    press_key(cx, "shift-tab");
    assert!(
        -scroll.offset().y > max - line,
        "at {} of {max}",
        -scroll.offset().y
    );
}

#[gpui::test]
fn a_screen_reader_gets_every_link(cx: &mut TestAppContext) {
    let (_, _, cx) = many_links(cx);
    cx.simulate_accessibility_activation();
    assert_eq!(made(cx), (0..LINKS).collect::<Vec<_>>());
    let tree = cx
        .update(|window, _| window.debug_a11y_tree_json())
        .unwrap();
    for n in [0, LINKS / 2, LINKS - 1] {
        assert!(tree.contains(&format!("\"link {n}\"")), "link {n}");
    }
}

#[test]
fn positions_are_those_gpui_gives() {
    let mut app = TestApp::with_text_system(Arc::new(WideMonoTextSystem));
    in_prepaint(&mut app, |window, cx| {
        let style = TextStyle {
            font_family: BODY.into(),
            font_size: px(16.).into(),
            ..Default::default()
        };
        let text = "first line that wraps around onto rows\nsecond one, longer still, that wraps \
                    onto several rows of its own\n\nשלום עולם שלום עולם שלום עולם\nand the last";
        let styled =
            StyledText::new(SharedString::from(text)).with_runs(text_runs(text.len(), &style, &[]));
        let layout = styled.layout().clone();
        let mut element = gpui::IntoElement::into_any_element(styled);
        element.layout_as_root(
            size(
                gpui::AvailableSpace::Definite(px(80.)),
                gpui::AvailableSpace::MinContent,
            ),
            window,
            cx,
        );
        element.prepaint_at(point(px(3.), px(7.)), window, cx);
        let lines = LinePositions::new(&layout, TextAlign::Left);
        for index in 0..text.len() + 3 {
            if !text.is_char_boundary(index.min(text.len())) {
                continue;
            }
            assert_eq!(
                lines.position(index),
                layout.position_for_index(index),
                "at {index}"
            );
        }
        let top = layout.bounds().top();
        let far = top + px(10_000.);
        assert_eq!(lines.text_between(top, far), 0..text.len());
        assert_eq!(lines.text_between(far, far + px(1.)), 0..0);
        assert_eq!(lines.text_between(top - px(9.), top), 0..0);
        // One row is less than the line it is of.
        let row = lines.text_between(top, top + px(1.));
        assert_eq!(row.start, 0);
        assert!(!row.is_empty() && row.end < text.find('\n').unwrap());
    });
}
