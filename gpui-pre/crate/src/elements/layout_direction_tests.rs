//! Right-to-left layouts: mirrored boxes, the direction elements see, and
//! the things that follow it (scrolling, anchored elements, styles).

use crate::{
    AnyElement, App, Bounds, Context, Corners, InteractiveElement as _, IntoElement,
    LayoutDirection, ParentElement as _, Pixels, Render, ScrollHandle,
    StatefulInteractiveElement as _, Style, Styled as _, TestAppContext, Window, anchored, canvas,
    deferred, div, point, px, size,
};
use std::{cell::RefCell, rc::Rc};

type Seen = Rc<RefCell<Vec<(Bounds<Pixels>, LayoutDirection)>>>;

/// A box `width` wide and 10 tall that notes where it was placed and the
/// direction it was drawn in.
fn probe(seen: &Seen, width: f32) -> impl IntoElement {
    let seen = seen.clone();
    div().w(px(width)).h(px(10.)).flex_shrink_0().child(
        canvas(
            move |bounds, window, _| {
                seen.borrow_mut().push((bounds, window.layout_direction()));
            },
            |_, _, _, _| {},
        )
        .size_full(),
    )
}

fn draw(
    cx: &mut TestAppContext,
    direction: LayoutDirection,
    build: impl FnOnce(&mut Window, &mut App) -> AnyElement,
) {
    cx.update(|cx| cx.set_layout_direction(direction));
    cx.add_empty_window()
        .draw(point(px(0.), px(0.)), size(px(100.), px(100.)), build);
}

/// A window's view showing what `build` makes, 100 pixels square.
struct Harness(Box<dyn Fn() -> AnyElement>);

impl Render for Harness {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().w(px(100.)).h(px(100.)).child((self.0)())
    }
}

fn draw_in_view(
    cx: &mut TestAppContext,
    direction: LayoutDirection,
    build: impl Fn() -> AnyElement + 'static,
) {
    cx.update(|cx| cx.set_layout_direction(direction));
    cx.add_window_view(move |_, _| Harness(Box::new(build)));
}

fn row(seen: &Seen) -> AnyElement {
    div()
        .w(px(100.))
        .flex()
        .pl(px(10.))
        .gap(px(5.))
        .child(probe(seen, 20.))
        .child(probe(seen, 30.))
        .into_any_element()
}

#[crate::test]
fn left_to_right_rows_are_unchanged(cx: &mut TestAppContext) {
    let seen = Seen::default();
    draw(cx, LayoutDirection::LeftToRight, |_, _| row(&seen));
    let seen = seen.borrow();
    assert_eq!(seen[0].0.origin.x, px(10.));
    assert_eq!(seen[1].0.origin.x, px(35.));
    assert!(seen.iter().all(|(_, d)| *d == LayoutDirection::LeftToRight));
}

#[crate::test]
fn right_to_left_rows_are_mirrored(cx: &mut TestAppContext) {
    let seen = Seen::default();
    draw(cx, LayoutDirection::RightToLeft, |_, _| row(&seen));
    let seen = seen.borrow();
    // The first child is the rightmost, the left padding on the right.
    assert_eq!(seen[0].0.origin.x, px(70.));
    assert_eq!(seen[0].0.size.width, px(20.));
    assert_eq!(seen[1].0.origin.x, px(35.));
    assert!(seen.iter().all(|(_, d)| *d == LayoutDirection::RightToLeft));
}

#[crate::test]
fn an_element_can_keep_left_to_right_in_a_right_to_left_window(cx: &mut TestAppContext) {
    let seen = Seen::default();
    draw(cx, LayoutDirection::RightToLeft, |_, _| {
        div()
            .w(px(100.))
            .flex()
            .child(probe(&seen, 20.))
            .child(
                div()
                    .layout_ltr()
                    .w(px(60.))
                    .flex()
                    .child(probe(&seen, 10.))
                    .child(probe(&seen, 10.)),
            )
            .into_any_element()
    });
    let seen = seen.borrow();
    assert_eq!(seen[0].0.origin.x, px(80.));
    assert_eq!(seen[0].1, LayoutDirection::RightToLeft);
    // The island sits mirrored (from 20 to 80), its children left to right.
    assert_eq!(seen[1].0.origin.x, px(20.));
    assert_eq!(seen[2].0.origin.x, px(30.));
    assert_eq!(seen[1].1, LayoutDirection::LeftToRight);
}

#[crate::test]
fn absolute_insets_are_mirrored(cx: &mut TestAppContext) {
    let seen = Seen::default();
    draw(cx, LayoutDirection::RightToLeft, |_, _| {
        div()
            .relative()
            .w(px(100.))
            .h(px(50.))
            .child(
                div()
                    .absolute()
                    .left(px(5.))
                    .top_0()
                    .child(probe(&seen, 20.)),
            )
            .into_any_element()
    });
    assert_eq!(seen.borrow()[0].0.origin.x, px(75.));
}

#[crate::test]
fn deferred_elements_keep_their_direction(cx: &mut TestAppContext) {
    let seen = Seen::default();
    let shown = seen.clone();
    draw_in_view(cx, LayoutDirection::LeftToRight, move || {
        div()
            .layout_rtl()
            .w(px(100.))
            .child(deferred(probe(&shown, 20.)))
            .into_any_element()
    });
    assert_eq!(seen.borrow()[0].1, LayoutDirection::RightToLeft);
}

#[crate::test]
fn anchored_elements_open_the_other_way(cx: &mut TestAppContext) {
    let seen = Seen::default();
    draw(cx, LayoutDirection::RightToLeft, |_, _| {
        div()
            .w(px(100.))
            .h(px(100.))
            .child(
                anchored()
                    .position(point(px(60.), px(10.)))
                    .child(probe(&seen, 20.)),
            )
            .into_any_element()
    });
    // Its top right corner (rather than top left) at the position.
    assert_eq!(seen.borrow()[0].0.origin.x, px(40.));
}

#[crate::test]
fn anchored_elements_stay_where_they_are_laid_out(cx: &mut TestAppContext) {
    for (direction, x) in [
        (LayoutDirection::LeftToRight, px(0.)),
        (LayoutDirection::RightToLeft, px(80.)),
    ] {
        let seen = Seen::default();
        draw(cx, direction, |_, _| {
            div()
                .w(px(100.))
                .h(px(100.))
                .child(anchored().child(probe(&seen, 20.)))
                .into_any_element()
        });
        assert_eq!(seen.borrow()[0].0.origin.x, x, "{direction:?}");
    }
}

#[crate::test]
fn right_to_left_boxes_scroll_right(cx: &mut TestAppContext) {
    // Offsets count from the content's start in either direction; the
    // content (200 wide in 100) is placed where it scrolled to.
    for (direction, wanted, expected, left) in [
        (LayoutDirection::LeftToRight, px(50.), px(0.), px(0.)),
        (LayoutDirection::LeftToRight, px(-50.), px(-50.), px(-50.)),
        (LayoutDirection::RightToLeft, px(50.), px(0.), px(-100.)),
        (LayoutDirection::RightToLeft, px(-50.), px(-50.), px(-50.)),
        (LayoutDirection::RightToLeft, px(-500.), px(-100.), px(0.)),
    ] {
        let handle = ScrollHandle::new();
        handle.set_offset(point(wanted, px(0.)));
        let seen = Seen::default();
        let (shown, scrolled) = (seen.clone(), handle.clone());
        draw_in_view(cx, direction, move || {
            div()
                .id("scroller")
                .w(px(100.))
                .flex()
                .overflow_x_scroll()
                .track_scroll(&scrolled)
                .child(probe(&shown, 200.))
                .into_any_element()
        });
        assert_eq!(handle.offset().x, expected, "{direction:?} {wanted:?}");
        assert_eq!(seen.borrow()[0].0.left(), left, "{direction:?} {wanted:?}");
    }
}

#[test]
fn mirrored_styles_swap_sides() {
    let mut style = Style::default();
    style.border_widths.left = px(1.).into();
    style.corner_radii = Corners {
        top_left: px(4.).into(),
        ..Default::default()
    };
    style.box_shadow = vec![crate::BoxShadow::new(px(2.), px(3.), crate::black())];
    style.mirror_horizontally();
    assert_eq!(style.border_widths.right, px(1.).into());
    assert_eq!(style.border_widths.left, px(0.).into());
    assert_eq!(style.corner_radii.top_right, px(4.).into());
    assert_eq!(style.box_shadow[0].offset, point(px(-2.), px(3.)));
}

#[test]
fn text_alignment_follows_the_direction() {
    use crate::TextAlign;
    let rtl = LayoutDirection::RightToLeft;
    assert_eq!(rtl.text_align(TextAlign::Left), TextAlign::Right);
    assert_eq!(rtl.text_align(TextAlign::Right), TextAlign::Left);
    assert_eq!(rtl.text_align(TextAlign::Center), TextAlign::Center);
    assert_eq!(
        LayoutDirection::LeftToRight.text_align(TextAlign::Left),
        TextAlign::Left
    );
}
