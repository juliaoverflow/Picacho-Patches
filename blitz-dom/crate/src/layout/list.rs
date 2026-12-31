use std::sync::Arc;

use blitz_traits::node_id::NodeId;
use markup5ever::local_name;
use parley::FontFamily;
use parley_web::{CaseTransform, InlineBuilder};
use style::computed_values::list_style_type::T as ListStyleType;
use style::properties::ComputedValues;
use style::{
    computed_values::list_style_position::T as ListStylePosition, counter_style::CounterStyle,
};
use stylo_taffy::CopyStyleGetters;

use crate::{
    BaseDocument,
    layout::generated::GeneratedLetters,
    node::{ListItemLayout, ListItemLayoutPosition, Marker},
    text::parley::{TextBrush, stylo_to_parley},
};

pub(super) const BULLET_FONT_FAMILY: &str = "Bullet, monospace, sans-serif";

/// Picacho patch: the layout of the last marker made, which the next item
/// shares if its marker would be laid out and painted alike. Each was kept for
/// every item, at several kilobytes.
#[derive(Default)]
pub(super) struct LastMarker(Option<MadeMarker>);

struct MadeMarker {
    text: Marker,
    /// What the layout was made with, its node aside.
    shaped: parley::TextStyle<'static, 'static, TextBrush>,
    /// The item's computed style, for what is painted but not laid out.
    painted: style::servo_arc::Arc<ComputedValues>,
    layout: Arc<parley::Layout<TextBrush>>,
}

pub(super) fn collect_list_item_children(
    doc: &mut BaseDocument,
    last: &mut LastMarker,
    index: &mut isize,
    reversed: bool,
    node_id: NodeId,
) {
    let step = if reversed { -1 } else { 1 };
    for child in doc.nodes[node_id].children.clone() {
        // Picacho patch: each marker is shaped.
        if doc.ask_watch() {
            return;
        }
        // What the marker being replaced held is free again.
        if let Some(element_data) = doc.nodes[child].element_data_mut()
            && let Some(old) = element_data.list_item_data.take()
        {
            doc.generated_letters.give_back(old.generated_letters);
        }
        if let Some(layout) = node_list_item_child(doc, last, child, *index) {
            let node = &mut doc.nodes[child];
            node.element_data_mut().unwrap().list_item_data = Some(Box::new(layout));
            *index = index.saturating_add(step);
            // Picacho patch: an item that is a container of its own numbers
            // the items in it afresh, so here they are only counted. Going
            // into each cost levels times items.
            if is_inline_flow(doc, child) {
                collect_list_item_children(doc, last, index, reversed, child);
            } else {
                let within = isize::try_from(items_in(doc, child)).unwrap_or(isize::MAX);
                *index = index.saturating_add(within.saturating_mul(step));
            }
        }
    }
}

fn is_inline_flow(doc: &BaseDocument, node_id: NodeId) -> bool {
    doc.nodes[node_id]
        .primary_styles()
        .is_some_and(|style| style.get_box().display.is_inline_flow())
}

/// Whether a node takes a number: `display: list-item`, not a list itself, and
/// with a marker.
fn is_item(doc: &BaseDocument, node_id: NodeId) -> bool {
    let node = &doc.nodes[node_id];
    let Some(styles) = node.primary_styles() else {
        return false;
    };
    let is_list = node.element_data().is_some_and(|element_data| {
        matches!(
            element_data.name.local,
            local_name!("ol") | local_name!("ul"),
        )
    });
    styles.get_box().display.is_list_item()
        && !is_list
        && !matches!(styles.get_list_style_type().0, CounterStyle::None)
}

/// How many items are numbered through `node_id`'s: its own, theirs, and so
/// on. Each node's is kept while the boxes are built.
pub(super) fn items_in(doc: &mut BaseDocument, node_id: NodeId) -> usize {
    if let Some(&count) = doc.list_item_counts.get(&node_id) {
        return count;
    }
    let mut count = 0usize;
    for child in doc.nodes[node_id].children.clone() {
        if is_item(doc, child) {
            count = count.saturating_add(1 + items_in(doc, child));
        }
    }
    doc.list_item_counts.insert(node_id, count);
    count
}

// Return a child node which is of display: list-item
fn node_list_item_child(
    doc: &mut BaseDocument,
    last: &mut LastMarker,
    child_id: NodeId,
    index: isize,
) -> Option<ListItemLayout> {
    // We only care about elements with display: list-item (li's have this
    // automatically), and break on container elements when already in a list
    if !is_item(doc, child_id) {
        return None;
    }

    let node = &doc.nodes[child_id];
    let styles = node.primary_styles().unwrap();
    let list_style_type = styles.get_list_style_type();
    let list_style_position = styles.clone_list_style_position();
    let marker = marker_for_style(list_style_type, index, &mut doc.generated_letters)?;
    // Only what the sheet spells out was counted, not numbers and bullets.
    let generated_letters = match (&list_style_type.0, &marker) {
        (CounterStyle::String(_) | CounterStyle::Symbols { .. }, Marker::String(marker)) => {
            marker.chars().count()
        }
        _ => 0,
    };

    let position = match list_style_position {
        ListStylePosition::Inside => ListItemLayoutPosition::Inside,
        ListStylePosition::Outside => {
            let mut parley_style = stylo_to_parley::style(child_id, &styles);
            // The UA stylesheet gives `::marker` `white-space: pre` (CSS Lists 3
            // §3.1). Without it the builder collapses the trailing space of
            // "1. " away and an outside marker ends flush against the item text.
            parley_style.white_space_collapse = parley::WhiteSpaceCollapse::Preserve;

            if let Some(font_family) = font_for_bullet_style(list_style_type) {
                parley_style.font_family = font_family;
            }

            let mut shaped = parley_style.clone();
            shaped.brush = TextBrush::default();
            let alike = last.0.as_ref().filter(|made| {
                made.text == marker
                    && made.shaped == shaped
                    && made.painted.get_inherited_text() == styles.get_inherited_text()
            });
            let layout = match alike {
                Some(made) => made.layout.clone(),
                None => {
                    let mut font_ctx = doc.font_ctx.lock().unwrap();
                    let runs =
                        doc.layout_ctx
                            .style_run_builder(&mut font_ctx, doc.viewport.scale(), true);
                    let mut builder = InlineBuilder::new(
                        runs,
                        &mut doc.inline_scratch,
                        parley_style,
                        CaseTransform::NONE,
                        String::new(),
                    );
                    let marker_id = child_id.as_u64();
                    match &marker {
                        Marker::Char(char) => {
                            let mut buf = [0u8; 4];
                            builder.push_generated_text(marker_id, char.encode_utf8(&mut buf));
                        }
                        Marker::String(str) => builder.push_generated_text(marker_id, str),
                    };

                    let mut layout = parley::Layout::new();
                    builder.build_into(&mut layout);
                    let width = layout.calculate_content_widths().max;
                    layout.break_all_lines(Some(width));

                    let layout = Arc::new(layout);
                    last.0 = Some(MadeMarker {
                        text: marker.clone(),
                        shaped,
                        painted: (*styles).clone(),
                        layout: layout.clone(),
                    });
                    layout
                }
            };

            ListItemLayoutPosition::Outside(layout)
        }
    };

    Some(ListItemLayout {
        marker,
        position,
        content_box_subpixel_offset: taffy::Point::ZERO,
        generated_letters,
    })
}

// Determine the marker to render for a given list style type
fn marker_for_style(
    list_style_type: &ListStyleType,
    index: isize,
    letters: &mut GeneratedLetters,
) -> Option<Marker> {
    let ordinal = index.saturating_add(1);
    Some(match &list_style_type.0 {
        CounterStyle::None => return None,
        CounterStyle::Name(name) => match &*name.0 {
            // Letters begin at 1; CSS has numbers for what is before that.
            "lower-alpha" | "upper-alpha" if index < 0 => Marker::String(format!("{ordinal}. ")),
            "lower-alpha" => {
                let mut marker = String::new();
                build_alpha_marker(index as usize, &mut marker);
                Marker::String(format!("{marker}. "))
            }
            "upper-alpha" => {
                let mut marker = String::new();
                build_alpha_marker(index as usize, &mut marker);
                Marker::String(format!("{}. ", marker.to_ascii_uppercase()))
            }
            "decimal" => Marker::String(format!("{ordinal}. ")),
            "cjk-decimal" => Marker::String(match usize::try_from(ordinal) {
                Ok(ordinal) => cjk_decimal_marker(ordinal),
                Err(_) => format!("{ordinal}. "),
            }),
            "disc" => Marker::Char('•'),
            "circle" => Marker::Char('◦'),
            "square" => Marker::Char('▪'),
            "disclosure-open" => Marker::Char('▾'),
            "disclosure-closed" => Marker::Char('▸'),
            _ => Marker::Char('□'),
        },
        CounterStyle::String(atom_string) => {
            Marker::String(letters.take(atom_string.as_ref()).to_string())
        }
        CounterStyle::Symbols { symbols, .. } => {
            // Use symbols from counter-style definition
            let syms = &symbols.0;
            let len = syms.len();
            if len == 0 {
                Marker::Char('•')
            } else {
                // Cycle through symbols based on index: 1st, 2nd, 1st, 2nd, etc.
                let idx = index.rem_euclid(len as isize) as usize;
                // Symbol is String or Ident variant, extract the string value
                let sym = &syms[idx];
                let symbol: &str = match sym {
                    style::counter_style::Symbol::String(s) => s,
                    style::counter_style::Symbol::Ident(id) => &id.0,
                };
                Marker::String(letters.take(symbol).to_string())
            }
        }
    })
}

fn cjk_decimal_marker(ordinal: usize) -> String {
    const DIGITS: [char; 10] = ['〇', '一', '二', '三', '四', '五', '六', '七', '八', '九'];

    let exponent = ordinal.checked_ilog10().unwrap_or(0);
    // The digits and suffix each occupy three UTF-8 bytes.
    let mut marker = String::with_capacity(3 * (exponent as usize + 2));
    let mut divisor = 10usize.pow(exponent);
    while divisor != 0 {
        marker.push(DIGITS[(ordinal / divisor) % 10]);
        divisor /= 10;
    }
    marker.push('、');
    marker
}

// Override the font to our specific bullet font when rendering bullets
fn font_for_bullet_style(list_style_type: &ListStyleType) -> Option<FontFamily<'static>> {
    if list_style_type.0.is_bullet() {
        return Some(BULLET_FONT_FAMILY.into());
    }

    None
}

const ALPHABET: [char; 26] = [
    'a', 'b', 'c', 'd', 'e', 'f', 'g', 'h', 'i', 'j', 'k', 'l', 'm', 'n', 'o', 'p', 'q', 'r', 's',
    't', 'u', 'v', 'w', 'x', 'y', 'z',
];

// Construct alphanumeric marker from index, appending characters when index exceeds powers of 26
fn build_alpha_marker(index: usize, str: &mut String) {
    let rem = index % 26;
    let sym = ALPHABET[rem];
    str.insert(0, sym);
    let rest = (index - rem) as i64 / 26 - 1;
    if rest >= 0 {
        build_alpha_marker(rest as usize, str);
    }
}

#[cfg(test)]
mod tests {
    use crate::node::Marker;
    use style::{
        Atom,
        counter_style::CounterStyle,
        values::{CustomIdent, computed::ListStyleType},
    };

    use super::marker_for_style;

    fn list_style(s: &str) -> ListStyleType {
        ListStyleType(CounterStyle::Name(CustomIdent(Atom::from(s))))
    }

    #[test]
    fn test_marker_for_disc() {
        let result = marker_for_style(&ListStyleType::disc(), 0, &mut Default::default());
        assert_eq!(result, Some(Marker::Char('•')));
    }

    #[test]
    fn test_marker_for_decimal() {
        let result_1 = marker_for_style(&list_style("decimal"), 0, &mut Default::default());
        let result_2 = marker_for_style(&list_style("decimal"), 1, &mut Default::default());
        assert_eq!(result_1, Some(Marker::String("1. ".to_string())));
        assert_eq!(result_2, Some(Marker::String("2. ".to_string())));
    }

    #[test]
    fn test_marker_before_one() {
        let marker =
            |style, index| marker_for_style(&list_style(style), index, &mut Default::default());
        assert_eq!(
            marker("decimal", -1),
            Some(Marker::String("0. ".to_string()))
        );
        assert_eq!(
            marker("lower-alpha", -1),
            Some(Marker::String("0. ".to_string()))
        );
        assert_eq!(
            marker("cjk-decimal", -3),
            Some(Marker::String("-2. ".to_string()))
        );
        assert_eq!(
            marker("decimal", isize::MAX),
            Some(Marker::String(format!("{}. ", isize::MAX)))
        );
    }

    #[test]
    fn test_marker_for_lower_alpha() {
        let result_1 = marker_for_style(&list_style("lower-alpha"), 0, &mut Default::default());
        let result_2 = marker_for_style(&list_style("lower-alpha"), 1, &mut Default::default());
        let result_extended_1 =
            marker_for_style(&list_style("lower-alpha"), 26, &mut Default::default());
        let result_extended_2 =
            marker_for_style(&list_style("lower-alpha"), 27, &mut Default::default());
        assert_eq!(result_1, Some(Marker::String("a. ".to_string())));
        assert_eq!(result_2, Some(Marker::String("b. ".to_string())));
        assert_eq!(result_extended_1, Some(Marker::String("aa. ".to_string())));
        assert_eq!(result_extended_2, Some(Marker::String("ab. ".to_string())));
    }

    #[test]
    fn test_marker_for_upper_alpha() {
        let result_1 = marker_for_style(&list_style("upper-alpha"), 0, &mut Default::default());
        let result_2 = marker_for_style(&list_style("upper-alpha"), 1, &mut Default::default());
        let result_extended_1 =
            marker_for_style(&list_style("upper-alpha"), 26, &mut Default::default());
        let result_extended_2 =
            marker_for_style(&list_style("upper-alpha"), 27, &mut Default::default());
        assert_eq!(result_1, Some(Marker::String("A. ".to_string())));
        assert_eq!(result_2, Some(Marker::String("B. ".to_string())));
        assert_eq!(result_extended_1, Some(Marker::String("AA. ".to_string())));
        assert_eq!(result_extended_2, Some(Marker::String("AB. ".to_string())));
    }
}
