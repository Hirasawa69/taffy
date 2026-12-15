//! Gecko halves the free space around a centred box in whole app units (1/60 px): the start side gets the
//! truncated half and the end side the rest.
#[cfg(test)]
mod centering {
    use taffy::prelude::*;
    use taffy::style::{Direction, TextAlign};

    /// Lays a 40 by 40 box of style `child` out in a 50.05 px square of style `container`, which leaves 603 units of
    /// free space in each axis, and returns the units to the left of it and above it
    fn units_before(container: Style, child: Style) -> [i32; 2] {
        let mut taffy: TaffyTree<()> = TaffyTree::new();
        taffy.disable_rounding();
        let child = taffy.new_leaf(Style { size: Size::from_lengths(40.0, 40.0), ..child }).unwrap();
        let size = Size::from_lengths(50.05, 50.05);
        let root = taffy.new_with_children(Style { size, ..container }, &[child]).unwrap();
        taffy.compute_layout(root, Size::MAX_CONTENT).unwrap();
        let location = taffy.layout(child).unwrap().location;
        [location.x, location.y].map(|offset| {
            let units = (offset * 60.0).round();
            assert!((offset * 60.0 - units).abs() < 1e-2, "{offset}");
            units as i32
        })
    }

    /// Asserts that the box has 301 units at the inline start side
    fn assert_start_side_gets_smaller_half(container: Style, child: Style) {
        for (direction, expected) in [(Direction::Ltr, 301), (Direction::Rtl, 302)] {
            let [left, _] = units_before(Style { direction, ..container.clone() }, child.clone());
            assert_eq!(left, expected, "{:?} {direction:?}", container.display);
        }
    }

    fn auto_margins() -> Style {
        Style { margin: Rect { left: auto(), right: auto(), top: zero(), bottom: zero() }, ..Default::default() }
    }

    #[test]
    fn block_auto_margins() {
        assert_start_side_gets_smaller_half(Style { display: Display::Block, ..Default::default() }, auto_margins());
    }

    #[test]
    fn block_legacy_text_align() {
        let container = Style { display: Display::Block, text_align: TextAlign::LegacyCenter, ..Default::default() };
        assert_start_side_gets_smaller_half(container, Style { display: Display::Block, ..Default::default() });
    }

    #[test]
    fn flex_row_auto_margins() {
        assert_start_side_gets_smaller_half(Style { display: Display::Flex, ..Default::default() }, auto_margins());
    }

    #[test]
    fn flex_justify_content() {
        let container = Style { display: Display::Flex, justify_content: JustifyContent::CENTER, ..Default::default() };
        assert_start_side_gets_smaller_half(container, Style::default());
    }

    #[test]
    fn flex_column_align_items_and_auto_margins() {
        let container = Style { display: Display::Flex, flex_direction: FlexDirection::Column, ..Default::default() };
        assert_start_side_gets_smaller_half(container.clone(), auto_margins());
        let container = Style { align_items: AlignItems::CENTER, ..container };
        assert_start_side_gets_smaller_half(container, Style::default());
    }

    #[test]
    fn grid_justify_items_and_auto_margins() {
        let container = Style { display: Display::Grid, ..Default::default() };
        assert_start_side_gets_smaller_half(container.clone(), auto_margins());
        let container = Style { justify_items: AlignItems::CENTER, ..container };
        assert_start_side_gets_smaller_half(container, Style::default());
    }
    #[test]
    fn block_justify_self() {
        let child = Style { justify_self: Some(AlignItems::CENTER), ..Default::default() };
        assert_start_side_gets_smaller_half(Style { display: Display::Block, ..Default::default() }, child);
    }

    #[test]
    fn grid_justify_content() {
        let container = Style {
            display: Display::Grid,
            grid_template_columns: vec![length(40.0)],
            justify_content: JustifyContent::CENTER,
            ..Default::default()
        };
        assert_start_side_gets_smaller_half(container, Style::default());
    }

    #[test]
    fn absolute_auto_margins_and_self_alignment() {
        let container = Style { display: Display::Block, ..Default::default() };
        let child = Style { position: Position::Absolute, inset: Rect::zero(), ..Default::default() };
        assert_start_side_gets_smaller_half(container.clone(), Style { margin: Rect::auto(), ..child.clone() });
        let child = Style { justify_self: Some(AlignItems::CENTER), ..child };
        assert_start_side_gets_smaller_half(container, child);
    }

    /// A reversed flex axis starts at the other side; a static position does not follow it
    #[test]
    fn reversed_flex_axes() {
        use FlexDirection::{Column, ColumnReverse, Row, RowReverse};
        for (flex_direction, flex_wrap, direction, expected) in [
            (RowReverse, FlexWrap::NoWrap, Direction::Ltr, [302, 301]),
            (RowReverse, FlexWrap::NoWrap, Direction::Rtl, [301, 301]),
            (ColumnReverse, FlexWrap::NoWrap, Direction::Ltr, [301, 302]),
            (Row, FlexWrap::WrapReverse, Direction::Ltr, [301, 302]),
            (Column, FlexWrap::WrapReverse, Direction::Ltr, [302, 301]),
            (Column, FlexWrap::WrapReverse, Direction::Rtl, [301, 301]),
        ] {
            let container =
                Style { display: Display::Flex, flex_direction, flex_wrap, direction, ..Default::default() };
            let margins = Style { margin: Rect::auto(), ..Default::default() };
            assert_eq!(units_before(container.clone(), margins), expected, "{container:?}");
            let container = Style {
                justify_content: JustifyContent::CENTER,
                align_items: AlignItems::CENTER,
                align_content: AlignContent::STRETCH,
                ..container
            };
            assert_eq!(units_before(container.clone(), Style::default()), expected, "{container:?}");
            let lines = Style { align_content: AlignContent::CENTER, ..container.clone() };
            assert_eq!(units_before(lines.clone(), Style::default()), expected, "{lines:?}");
            let absolute = Style { position: Position::Absolute, ..Default::default() };
            let expected = if direction.is_rtl() { [302, 301] } else { [301, 301] };
            assert_eq!(units_before(container.clone(), absolute), expected, "{container:?}");
        }
    }
    /// The used margins of an over-constrained block hold the free space: on its end side, or where the legacy
    /// `text-align` of its container puts it (CSS2.2 10.3.3, `ReflowInput::CalculateBlockSideMargins`)
    #[test]
    fn over_constrained_block_margins() {
        for (text_align, direction, expected) in [
            (TextAlign::Auto, Direction::Ltr, [5.0, 45.0]),
            (TextAlign::Auto, Direction::Rtl, [45.0, 5.0]),
            (TextAlign::LegacyCenter, Direction::Ltr, [25.0, 25.0]),
            (TextAlign::LegacyRight, Direction::Ltr, [45.0, 5.0]),
            (TextAlign::LegacyLeft, Direction::Rtl, [5.0, 45.0]),
        ] {
            let mut taffy: TaffyTree<()> = TaffyTree::new();
            let margin = Rect { left: percent(0.05), right: percent(0.05), top: zero(), bottom: zero() };
            let inset = Rect { left: length(7.0), ..Rect::auto() };
            let size = Size::from_lengths(50.0, 10.0);
            let position = Position::Relative;
            let style = Style { display: Display::Block, position, size, margin, inset, ..Default::default() };
            let child = taffy.new_leaf(style).unwrap();
            let size = Size::from_lengths(100.0, 10.0);
            let style = Style { display: Display::Block, size, text_align, direction, ..Default::default() };
            let root = taffy.new_with_children(style, &[child]).unwrap();
            taffy.compute_layout(root, Size::MAX_CONTENT).unwrap();
            let layout = taffy.layout(child).unwrap();
            assert_eq!([layout.margin.left, layout.margin.right], expected, "{text_align:?} {direction:?}");
            assert_eq!(layout.location.x, expected[0] + 7.0, "{text_align:?} {direction:?}");
        }
    }
}
