#![cfg(feature = "block_layout")]
use taffy::prelude::*;
use taffy_test_helpers::new_test_tree;

fn block(margin_top: f32, margin_bottom: f32, height: Dimension) -> Style {
    Style {
        display: Display::Block,
        size: Size { width: auto(), height },
        margin: Rect { left: zero(), right: zero(), top: length(margin_top), bottom: length(margin_bottom) },
        ..Default::default()
    }
}

/// Margin collapsing changes where boxes are placed, but `Layout::margin` is each box's own margin
#[test]
fn layout_margin_excludes_collapsed_margins() {
    let mut taffy = new_test_tree();
    let inner = taffy.new_leaf(block(13.0, 20.0, length(10.0))).unwrap();
    let outer = taffy.new_with_children(block(8.0, 5.0, auto()), &[inner]).unwrap();
    let sibling = taffy.new_leaf(block(30.0, 0.0, length(10.0))).unwrap();
    let root = taffy
        .new_with_children(
            Style {
                display: Display::FlowRoot,
                size: Size { width: length(100.0), height: auto() },
                ..Default::default()
            },
            &[outer, sibling],
        )
        .unwrap();

    taffy.compute_layout(root, Size::MAX_CONTENT).unwrap();

    // The inner box's margins collapse through the outer box's edges
    let outer_layout = taffy.layout(outer).unwrap();
    assert_eq!(outer_layout.location.y, 13.0);
    assert_eq!(outer_layout.size.height, 10.0);
    assert_eq!(outer_layout.margin.top, 8.0);
    assert_eq!(outer_layout.margin.bottom, 5.0);

    let inner_layout = taffy.layout(inner).unwrap();
    assert_eq!(inner_layout.location.y, 0.0);
    assert_eq!(inner_layout.margin.top, 13.0);
    assert_eq!(inner_layout.margin.bottom, 20.0);

    // The sibling is placed after the largest of the adjoining margins (5, 20, 30)
    let sibling_layout = taffy.layout(sibling).unwrap();
    assert_eq!(sibling_layout.location.y, 53.0);
    assert_eq!(sibling_layout.margin.top, 30.0);
}

/// A block of a definite height passes its first child's top margin and its floats to the
/// formatting context it is in when that is measured too, as when it is laid out.
#[cfg(all(feature = "flexbox", feature = "float_layout"))]
#[test]
fn definite_height_block_passes_margins_and_floats_when_measured() {
    use taffy::style::Float;

    let block = |height: f32| Style {
        display: Display::Block,
        size: Size { width: auto(), height: length(height) },
        ..Default::default()
    };
    let margin = |top: f32| Rect { top: length(top), right: zero(), bottom: length(top), left: zero() };
    // The child of a 30 px high block, and the height of the item around both that block and a
    // 20 px high one after it.
    for (child, height) in [
        (Style { margin: margin(16.0), ..block(20.0) }, 66.0),
        (Style { float: Float::Left, size: Size::from_lengths(10.0, 80.0), ..block(0.0) }, 80.0),
        (block(20.0), 50.0),
    ] {
        let mut taffy = new_test_tree();
        let child = taffy.new_leaf(child).unwrap();
        let definite = taffy.new_with_children(block(30.0), &[child]).unwrap();
        let after = taffy.new_leaf(block(20.0)).unwrap();
        let item = taffy
            .new_with_children(Style { display: Display::Block, ..Default::default() }, &[definite, after])
            .unwrap();
        let root = taffy
            .new_with_children(
                Style {
                    display: Display::Flex,
                    align_items: AlignItems::START,
                    size: Size { width: length(200.0), height: auto() },
                    ..Default::default()
                },
                &[item],
            )
            .unwrap();
        taffy.compute_layout(root, Size::MAX_CONTENT).unwrap();
        assert_eq!(taffy.layout(item).unwrap().size.height, height);
        assert_eq!(taffy.layout(root).unwrap().size.height, height);
    }
}

/// What leaves a block of a definite height is the same each time it is measured, and the margins
/// that stay in it or are its own count once.
#[cfg(all(feature = "flexbox", feature = "float_layout"))]
#[test]
fn definite_height_block_measures_as_it_is_laid_out() {
    use taffy::style::Float;

    let block = |margin: f32, height: Dimension| block(margin, margin, height);
    let float = || Style {
        display: Display::Block,
        float: Float::Left,
        size: Size::from_lengths(10.0, 80.0),
        ..Default::default()
    };
    let padded = |padding: f32| Style {
        padding: Rect { top: length(padding), bottom: zero(), left: zero(), right: zero() },
        ..block(5.0, length(30.0))
    };
    let hidden = || Style { display: Display::None, ..Default::default() };
    // A block, its children, and the height of the item that holds it between two 20 px high blocks
    for (index, (parent, children, height)) in [
        (block(0.0, length(30.0)), vec![float()], 100.0),
        (padded(0.0), vec![float()], 105.0),
        (padded(1.0), vec![float()], 106.0),
        // The margins of the first child and of those before it collapsed through leave, and only they
        (
            block(0.0, length(30.0)),
            vec![block(0.0, length(0.0)), block(9.0, length(0.0)), block(7.0, length(5.0))],
            79.0,
        ),
        (block(0.0, length(30.0)), vec![block(2.0, length(5.0)), block(9.0, length(5.0))], 72.0),
        (padded(0.0), vec![block(9.0, length(5.0))], 84.0),
        (padded(1.0), vec![block(9.0, length(5.0))], 80.0),
        // One of no height is collapsed through, whatever it holds without a box
        (block(6.0, length(0.0)), vec![hidden()], 46.0),
        (block(6.0, length(0.0)), vec![hidden(), block(8.0, length(0.0))], 48.0),
        (block(6.0, length(0.0)), vec![block(8.0, length(5.0))], 54.0),
    ]
    .into_iter()
    .enumerate()
    {
        let mut taffy = new_test_tree();
        let children = children.into_iter().map(|child| taffy.new_leaf(child).unwrap()).collect::<Vec<_>>();
        let before = taffy.new_leaf(block(0.0, length(20.0))).unwrap();
        let definite = taffy.new_with_children(parent, &children).unwrap();
        let after = taffy.new_leaf(block(0.0, length(20.0))).unwrap();
        let item = taffy.new_with_children(block(0.0, auto()), &[before, definite, after]).unwrap();
        // An item is measured more than once before it is laid out
        let container = |direction| Style {
            display: Display::Flex,
            flex_direction: direction,
            align_items: AlignItems::START,
            ..Default::default()
        };
        let column = taffy.new_with_children(container(FlexDirection::Column), &[item]).unwrap();
        let row = taffy.new_with_children(container(FlexDirection::Row), &[column]).unwrap();
        taffy.compute_layout(row, Size::MAX_CONTENT).unwrap();
        let reach = taffy.layout(after).unwrap().location.y + 20.0;
        let reach = if index < 3 { height } else { reach };
        assert_eq!(reach, height, "laid out, case {index}");
        assert_eq!(taffy.layout(item).unwrap().size.height, height, "measured, case {index}");
        assert_eq!(taffy.layout(row).unwrap().size.height, height, "measured around, case {index}");
    }
}
