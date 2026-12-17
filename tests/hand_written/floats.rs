#![cfg(feature = "float_layout")]
use taffy::compute::FloatContext;
use taffy::geometry::Point;
use taffy::prelude::*;

use taffy::style::{Clear, Direction, Float, FloatDirection, TextAlign};
use taffy_test_helpers::{new_test_tree, TestNodeContext};

/// Regression test for <https://wpt.live/css/CSS2/floats-clear/floats-146.xht>
///
/// A right float placed after two left floats must not be placed higher than the
/// outer top of the earlier floats (CSS2 float rule 5). This scenario previously
/// panicked in `FloatContext::subdivide_segment` when the float's end coincided
/// with an existing segment boundary due to floating point imprecision.
#[test]
fn float_no_higher_than_earlier_floats() {
    let mut taffy = new_test_tree();

    let block = |width: f32, height: f32, float: Float| Style {
        display: Display::Block,
        float,
        size: Size { width: length(width), height: length(height) },
        ..Default::default()
    };

    // Spacer block advancing the flow position to a fractional y offset (43.2)
    let spacer = taffy.new_leaf(block(400.0, 43.2, Float::None)).unwrap();
    let float_a = taffy.new_leaf(block(258.0, 42.0, Float::Left)).unwrap();
    let float_b = taffy.new_leaf(block(298.0, 42.0, Float::Left)).unwrap();
    let float_c = taffy.new_leaf(block(98.0, 42.0, Float::Right)).unwrap();

    let root = taffy
        .new_with_children(
            Style {
                display: Display::Block,
                size: Size { width: length(400.0), height: auto() },
                ..Default::default()
            },
            &[spacer, float_a, float_b, float_c],
        )
        .unwrap();

    taffy.compute_layout(root, Size::MAX_CONTENT).unwrap();

    let layout_a = taffy.layout(float_a).unwrap();
    let layout_b = taffy.layout(float_b).unwrap();
    let layout_c = taffy.layout(float_c).unwrap();

    // A is placed below the spacer
    assert_eq!(layout_a.location, Point { x: 0.0, y: 43.0 });
    // B does not fit next to A, so is placed below it
    assert_eq!(layout_b.location, Point { x: 0.0, y: 85.0 });
    // C must not be placed higher than B (it fits next to B on the right)
    assert_eq!(layout_c.location, Point { x: 302.0, y: 85.0 });
}

/// Regression test for <https://wpt.live/css/CSS2/floats-clear/margin-collapse-033.xht>
///
/// Floats that occupy no horizontal space (e.g. a zero-width float) still affect
/// `clear`: a cleared block must be placed past the bottom of all floats on the
/// relevant side, regardless of their width.
#[test]
fn clear_past_zero_width_float() {
    let mut taffy = new_test_tree();

    // float: left with auto width resolving to 0
    let floated = taffy
        .new_leaf(Style {
            display: Display::Block,
            float: Float::Left,
            size: Size { width: auto(), height: length(1.0) },
            ..Default::default()
        })
        .unwrap();
    let cleared = taffy.new_leaf(Style { display: Display::Block, clear: Clear::Left, ..Default::default() }).unwrap();
    let sibling = taffy
        .new_leaf(Style {
            display: Display::Block,
            margin: Rect { top: length(99.0), ..Rect::zero() },
            ..Default::default()
        })
        .unwrap();

    let container = taffy
        .new_with_children(
            Style {
                display: Display::Block,
                size: Size { width: length(100.0), height: auto() },
                ..Default::default()
            },
            &[floated, cleared, sibling],
        )
        .unwrap();
    let root = taffy.new_with_children(Style { display: Display::Block, ..Default::default() }, &[container]).unwrap();

    taffy.compute_layout(root, Size::MAX_CONTENT).unwrap();

    // The cleared (self-collapsing) block is placed below the float (y=1). Its clearance
    // prevents the sibling's 99px margin from collapsing with preceding margins, so the
    // container's height is 1 + 99 = 100.
    assert_eq!(taffy.layout(container).unwrap().size.height, 100.0);
}

fn float_block(width: f32, height: f32, float: Float) -> Style {
    Style {
        display: Display::Block,
        float,
        size: Size { width: length(width), height: length(height) },
        ..Default::default()
    }
}

fn root_style(width: f32) -> Style {
    Style { display: Display::Block, size: Size { width: length(width), height: auto() }, ..Default::default() }
}

/// Regression test for <https://wpt.live/css/CSS2/floats/floats-rule3-outside-left-001.xht>
///
/// CSS2 float rule 7: a float that is wider than its containing block and has no other
/// float beside it may overflow the containing block's edge rather than being pushed down.
#[test]
fn oversized_float_overflows_containing_block() {
    let mut taffy = new_test_tree();

    let float_a = taffy.new_leaf(float_block(150.0, 50.0, Float::Left)).unwrap();
    let root = taffy.new_with_children(root_style(100.0), &[float_a]).unwrap();

    taffy.compute_layout(root, Size::MAX_CONTENT).unwrap();

    assert_eq!(taffy.layout(float_a).unwrap().location, Point { x: 0.0, y: 0.0 });
}

/// CSS2 float rules 3 & 7: a float with another float beside it must not overlap that float
/// (rule 3) nor extend past the containing block's opposite edge (rule 7) - it must move down.
#[test]
fn float_beside_existing_float_moves_down_instead_of_overflowing() {
    let mut taffy = new_test_tree();

    // Rule 3: an opposite-direction float that doesn't fit must move down, not overlap
    let left = taffy.new_leaf(float_block(60.0, 50.0, Float::Left)).unwrap();
    let right = taffy.new_leaf(float_block(60.0, 50.0, Float::Right)).unwrap();
    // Rule 7: a same-direction float that doesn't fit must move down, not overflow the
    // containing block's trailing edge
    let left2 = taffy.new_leaf(float_block(60.0, 50.0, Float::Left)).unwrap();

    let root = taffy.new_with_children(root_style(100.0), &[left, right, left2]).unwrap();

    taffy.compute_layout(root, Size::MAX_CONTENT).unwrap();

    assert_eq!(taffy.layout(left).unwrap().location, Point { x: 0.0, y: 0.0 });
    assert_eq!(taffy.layout(right).unwrap().location, Point { x: 40.0, y: 50.0 });
    assert_eq!(taffy.layout(left2).unwrap().location, Point { x: 0.0, y: 100.0 });
}

/// Regression test for auto-margins-used-values-with-floats.tentative.html.
#[test]
fn auto_margins_exclude_float_avoidance_offsets() {
    for direction in [Direction::Ltr, Direction::Rtl] {
        for (left_float_width, right_float_width) in [(0.0, 20.0), (20.0, 0.0), (20.0, 20.0), (0.0, 0.0)] {
            let mut taffy = new_test_tree();
            let left_float = taffy.new_leaf(float_block(left_float_width, 40.0, Float::Left)).unwrap();
            let right_float = taffy.new_leaf(float_block(right_float_width, 40.0, Float::Right)).unwrap();
            let auto_sides = [(true, true), (true, false), (false, true)];
            let boxes: Vec<_> = auto_sides
                .iter()
                .map(|&(left_auto, right_auto)| {
                    taffy
                        .new_leaf(Style {
                            display: Display::FlowRoot,
                            direction,
                            size: Size { width: length(40.0), height: length(10.0) },
                            margin: Rect {
                                left: if left_auto { auto() } else { zero() },
                                right: if right_auto { auto() } else { zero() },
                                top: auto(),
                                bottom: auto(),
                            },
                            ..Default::default()
                        })
                        .unwrap()
                })
                .collect();
            let children: Vec<_> = [left_float, right_float].into_iter().chain(boxes.iter().copied()).collect();
            let root = taffy
                .new_with_children(
                    Style {
                        display: Display::FlowRoot,
                        direction,
                        size: Size { width: length(100.0), height: auto() },
                        padding: Rect { left: length(5.0), right: length(5.0), top: length(5.0), bottom: length(5.0) },
                        ..Default::default()
                    },
                    &children,
                )
                .unwrap();

            taffy.compute_layout(root, Size::MAX_CONTENT).unwrap();

            for (index, (&node, &(left_auto, right_auto))) in boxes.iter().zip(&auto_sides).enumerate() {
                let layout = taffy.layout(node).unwrap();
                let free_space = 90.0 - left_float_width - right_float_width - 40.0;
                let alignment_margin = free_space / (u8::from(left_auto) + u8::from(right_auto)) as f32;
                let left_gap = if left_auto { alignment_margin } else { 0.0 };
                assert_eq!(
                    layout.location,
                    Point { x: 5.0 + left_float_width + left_gap, y: 5.0 + index as f32 * 10.0 }
                );
                assert_eq!(layout.size, Size { width: 40.0, height: 10.0 });
                assert_eq!(layout.margin.left, if left_auto { alignment_margin } else { 0.0 });
                assert_eq!(layout.margin.right, if right_auto { alignment_margin } else { 0.0 });
                assert_eq!(layout.margin.top, 0.0);
                assert_eq!(layout.margin.bottom, 0.0);
            }
        }
    }
}

#[test]
fn float_avoiding_auto_margins_in_nested_block_ignore_relative_insets_and_clearance() {
    for direction in [Direction::Ltr, Direction::Rtl] {
        let mut taffy = new_test_tree();
        let left_float = taffy.new_leaf(float_block(40.0, 40.0, Float::Left)).unwrap();
        let right_float = taffy.new_leaf(float_block(60.0, 40.0, Float::Right)).unwrap();
        let box_style = Style {
            display: Display::FlowRoot,
            direction,
            size: Size { width: length(40.0), height: length(10.0) },
            margin: Rect { left: auto(), right: auto(), top: zero(), bottom: zero() },
            ..Default::default()
        };
        let relative_box = taffy
            .new_leaf(Style {
                position: Position::Relative,
                inset: Rect { left: length(7.0), ..Rect::auto() },
                ..box_style.clone()
            })
            .unwrap();
        let cleared_box = taffy.new_leaf(Style { clear: Clear::Both, ..box_style }).unwrap();
        let nested = taffy
            .new_with_children(
                Style {
                    display: Display::Block,
                    direction,
                    margin: Rect { left: length(20.0), right: length(30.0), ..Rect::zero() },
                    padding: Rect { left: length(5.0), right: length(7.0), ..Rect::zero() },
                    border: Rect { left: length(3.0), right: length(5.0), ..Rect::zero() },
                    ..Default::default()
                },
                &[relative_box, cleared_box],
            )
            .unwrap();
        let root = taffy
            .new_with_children(
                Style {
                    display: Display::FlowRoot,
                    direction,
                    size: Size { width: length(200.0), height: auto() },
                    padding: Rect { left: length(10.0), right: length(10.0), top: length(10.0), bottom: length(10.0) },
                    ..Default::default()
                },
                &[left_float, right_float, nested],
            )
            .unwrap();

        taffy.compute_layout(root, Size::MAX_CONTENT).unwrap();

        let relative_layout = taffy.layout(relative_box).unwrap();
        assert_eq!(relative_layout.location, Point { x: 47.0, y: 0.0 });
        assert_eq!(relative_layout.margin.left, 20.0);
        assert_eq!(relative_layout.margin.right, 20.0);
        let cleared_layout = taffy.layout(cleared_box).unwrap();
        assert_eq!(cleared_layout.location, Point { x: 43.0, y: 40.0 });
        assert_eq!(cleared_layout.margin.left, 35.0);
        assert_eq!(cleared_layout.margin.right, 35.0);
        let nested_layout = taffy.layout(nested).unwrap();
        assert_eq!(nested_layout.location, Point { x: 30.0, y: 10.0 });
        assert_eq!(nested_layout.margin.left, 20.0);
        assert_eq!(nested_layout.margin.right, 30.0);
    }
}

/// A block formatting context root next to a float that legacy `text-align` aligns takes its place within the
/// space that the float leaves over
#[test]
fn legacy_text_align_aligns_float_avoiding_box_in_the_space_floats_leave() {
    for (text_align, direction, x) in [
        (TextAlign::Auto, Direction::Ltr, 20.0),
        (TextAlign::Auto, Direction::Rtl, 60.0),
        (TextAlign::LegacyLeft, Direction::Rtl, 20.0),
        (TextAlign::LegacyCenter, Direction::Ltr, 40.0),
        (TextAlign::LegacyCenter, Direction::Rtl, 40.0),
        (TextAlign::LegacyRight, Direction::Ltr, 60.0),
    ] {
        let mut taffy = new_test_tree();
        let float = taffy.new_leaf(float_block(20.0, 10.0, Float::Left)).unwrap();
        let aligned = taffy
            .new_leaf(Style {
                display: Display::FlowRoot,
                size: Size { width: length(40.0), height: length(10.0) },
                ..Default::default()
            })
            .unwrap();
        let root = taffy
            .new_with_children(
                Style {
                    display: Display::FlowRoot,
                    direction,
                    text_align,
                    size: Size { width: length(100.0), height: auto() },
                    ..Default::default()
                },
                &[float, aligned],
            )
            .unwrap();
        taffy.compute_layout(root, Size::MAX_CONTENT).unwrap();
        let location = taffy.layout(aligned).unwrap().location;
        assert_eq!(location, Point { x, y: 0.0 }, "{text_align:?} {direction:?}");
    }
}

/// The floats in a block are placed relative to where `direction`, `auto` margins and legacy `text-align` put it
#[test]
fn floats_go_by_the_aligned_position_of_the_block_they_are_in() {
    let zero_margin = Rect { left: length(0.0), right: length(0.0), top: length(0.0), bottom: length(0.0) };
    let wide_margin = Rect { left: length(80.0), right: length(40.0), ..zero_margin };
    let auto_margin = Rect { left: auto(), right: auto(), ..zero_margin };
    for (text_align, direction, margin, block_x, float_x) in [
        (TextAlign::Auto, Direction::Ltr, zero_margin, 0.0, 15.0),
        (TextAlign::Auto, Direction::Rtl, zero_margin, 50.0, 0.0),
        (TextAlign::LegacyCenter, Direction::Ltr, zero_margin, 25.0, 0.0),
        (TextAlign::LegacyRight, Direction::Ltr, zero_margin, 50.0, 0.0),
        (TextAlign::Auto, Direction::Ltr, auto_margin, 25.0, 0.0),
        // Over-constrained: the block sticks out at the end side
        (TextAlign::Auto, Direction::Ltr, wide_margin, 80.0, 0.0),
        (TextAlign::Auto, Direction::Rtl, wide_margin, 10.0, 5.0),
    ] {
        let mut taffy = new_test_tree();
        let outer_float = taffy.new_leaf(float_block(15.0, 10.0, Float::Left)).unwrap();
        let inner_float = taffy.new_leaf(float_block(10.0, 10.0, Float::Left)).unwrap();
        let block = taffy
            .new_with_children(
                Style {
                    display: Display::Block,
                    size: Size { width: length(50.0), height: auto() },
                    margin,
                    ..Default::default()
                },
                &[inner_float],
            )
            .unwrap();
        let root = taffy
            .new_with_children(
                Style {
                    display: Display::FlowRoot,
                    direction,
                    text_align,
                    size: Size { width: length(100.0), height: auto() },
                    ..Default::default()
                },
                &[outer_float, block],
            )
            .unwrap();
        taffy.compute_layout(root, Size::MAX_CONTENT).unwrap();
        let case = format!("{text_align:?} {direction:?} {margin:?}");
        assert_eq!(taffy.layout(block).unwrap().location.x, block_x, "{case}");
        assert_eq!(taffy.layout(inner_float).unwrap().location.x, float_x, "{case}");
    }
}

/// The side of a content slot that has no float ends where the containing block does, also past the edge of the
/// Block Formatting Context
#[test]
fn content_slot_is_limited_only_at_the_side_of_the_float() {
    let mut context = FloatContext::new();
    context.set_width(100.0);
    let float_size = Size { width: 15.0, height: 10.0 };
    context.place_floated_box(0, float_size, 0.0, [0.0, 5.0], FloatDirection::Left, Clear::None);
    for (insets, x, width) in [([0.0, 5.0], 15.0, 80.0), ([0.0, 0.0], 15.0, 85.0), ([80.0, -30.0], 80.0, 50.0)] {
        let slot = context.find_content_slot(0.0, insets, Clear::None, None);
        assert_eq!((slot.x, slot.width), (x, width), "{insets:?}");
    }
}

/// The floats a block formatting context contains end at its content edge: its bottom padding and
/// border come after them
#[test]
fn formatting_context_pads_below_its_floats() {
    // In-flow height, float height, and the height of the box
    for (in_flow, floated, height) in [(0.0, 40.0, 60.0), (10.0, 40.0, 60.0), (50.0, 40.0, 70.0), (0.0, 0.0, 20.0)] {
        let mut taffy = new_test_tree();
        let float = taffy.new_leaf(float_block(30.0, floated, Float::Left)).unwrap();
        let block = taffy.new_leaf(float_block(30.0, in_flow, Float::None)).unwrap();
        let style = Style {
            padding: Rect { left: zero(), right: zero(), top: length(8.0), bottom: length(7.0) },
            border: Rect { left: zero(), right: zero(), top: length(2.0), bottom: length(3.0) },
            ..root_style(200.0)
        };
        let root = taffy.new_with_children(style, &[float, block]).unwrap();
        taffy.compute_layout(root, Size::MAX_CONTENT).unwrap();
        assert_eq!(taffy.layout(root).unwrap().size.height, height, "in flow {in_flow}, floated {floated}");
    }
}

/// Lay out `children` with a 80x40 left float before them in a block 200 wide, and return where they are
fn beside_a_float(taffy: &mut TaffyTree<TestNodeContext>, children: &[NodeId]) -> Vec<(f32, f32, f32)> {
    let float = taffy.new_leaf(float_block(80.0, 40.0, Float::Left)).unwrap();
    let children = [&[float], children].concat();
    let root = taffy.new_with_children(root_style(200.0), &children).unwrap();
    taffy.compute_layout(root, Size::MAX_CONTENT).unwrap();
    let place = |&child| {
        let layout = taffy.layout(child).unwrap();
        (layout.location.x, layout.location.y, layout.size.width)
    };
    children[1..].iter().map(place).collect()
}

/// A box that avoids floats is as wide as they leave it, and goes below them when it does not fit by
/// its own width, its least one or that of a sizing keyword, which is about the container
#[test]
fn float_avoiding_box_goes_below_floats_it_does_not_fit_beside() {
    let cases = [
        (Dimension::auto(), auto(), (80.0, 0.0, 120.0)),
        (length(120.0), auto(), (80.0, 0.0, 120.0)),
        (length(121.0), auto(), (0.0, 40.0, 121.0)),
        (percent(0.5), auto(), (80.0, 0.0, 100.0)),
        (Dimension::auto(), length(130.0), (0.0, 40.0, 200.0)),
        (Dimension::stretch(), auto(), (0.0, 40.0, 200.0)),
    ];
    for (width, least, expected) in cases {
        for is_table in [false, true] {
            if is_table && (width.is_auto() || width.is_stretch()) {
                continue;
            }
            let mut taffy = new_test_tree();
            let style = Style {
                display: Display::FlowRoot,
                item_is_table: is_table,
                size: Size { width, height: length(30.0) },
                min_size: Size { width: least, height: auto() },
                ..Default::default()
            };
            let item = taffy.new_leaf(style).unwrap();
            assert_eq!(beside_a_float(&mut taffy, &[item]), [expected], "{width:?} {least:?} {is_table}");
        }
    }
}

/// What is in a block goes around floats where the margins that collapse with the block's put it; a
/// box that has to go below them keeps its margin, and the block goes up again
#[test]
fn blocks_go_around_floats_below_the_margins_of_their_first_blocks() {
    // The width and top margin of the box in the block, where both are, and the box
    for (width, margin, block_y, (x, y)) in [
        (80.0, 10.0, 30.0, (80.0, 0.0)),
        (80.0, 20.0, 40.0, (0.0, 0.0)),
        (130.0, 20.0, 40.0, (0.0, 0.0)),
        (130.0, 10.0, 20.0, (0.0, 20.0)),
    ] {
        let mut taffy = new_test_tree();
        let top = |margin| Rect { left: zero(), right: zero(), top: length(margin), bottom: zero() };
        let style = Style { display: Display::FlowRoot, margin: top(margin), ..float_block(width, 30.0, Float::None) };
        let item = taffy.new_leaf(style).unwrap();
        // A float in the block is placed anew with it
        let float = taffy.new_leaf(float_block(30.0, 5.0, Float::Right)).unwrap();
        let inner =
            taffy.new_with_children(Style { display: Display::Block, ..Default::default() }, &[item, float]).unwrap();
        let outer = taffy.new_with_children(Style { display: Display::Block, ..Default::default() }, &[inner]).unwrap();
        let before = taffy.new_leaf(float_block(10.0, 20.0, Float::None)).unwrap();
        let places = beside_a_float(&mut taffy, &[before, outer]);
        assert_eq!(places[1], (0.0, block_y, 200.0), "{width} {margin}");
        let layout = taffy.layout(item).unwrap();
        assert_eq!((layout.location.x, layout.location.y), (x, y), "{width} {margin}");
        let location = taffy.layout(float).unwrap().location;
        assert_eq!((location.x, location.y), (170.0, y + 30.0), "{width} {margin}");
    }
}

/// A left float and a block with a box that has to go below it, after which `next` comes in the block
fn cleared_row(taffy: &mut TaffyTree<TestNodeContext>, next: &[NodeId]) -> ([NodeId; 2], NodeId) {
    let float = Style { clear: Clear::Both, ..float_block(80.0, 30.0, Float::Left) };
    let float = taffy.new_leaf(float).unwrap();
    let margin = Rect { top: length(10.0), ..Rect::zero() };
    let style = Style { display: Display::FlowRoot, margin, ..float_block(150.0, 10.0, Float::None) };
    let item = taffy.new_leaf(style).unwrap();
    let children = [&[item], next].concat();
    let block = taffy.new_with_children(Style { display: Display::Block, ..Default::default() }, &children).unwrap();
    ([float, block], item)
}

/// Any number of blocks can have clearance, one after the other or in each other, and each is laid out
/// twice at most: the nested ones would not end otherwise
#[test]
fn blocks_have_clearance_in_long_lists_and_deep_trees() {
    let mut taffy = new_test_tree();
    let rows: Vec<_> = (0..200).map(|_| cleared_row(&mut taffy, &[])).collect();
    let children: Vec<_> = rows.iter().flat_map(|(children, _)| *children).collect();
    let root = taffy.new_with_children(root_style(200.0), &children).unwrap();
    taffy.compute_layout(root, Size::MAX_CONTENT).unwrap();
    for (index, (children, item)) in rows.iter().enumerate() {
        let y = taffy.layout(children[1]).unwrap().location.y + taffy.layout(*item).unwrap().location.y;
        assert_eq!(y, 40.0 * index as f32 + 30.0, "row {index}");
    }

    let mut taffy = new_test_tree();
    let mut next = Vec::new();
    let mut rows = Vec::new();
    for _ in 0..40 {
        let (children, item) = cleared_row(&mut taffy, &next);
        rows.insert(0, (children[1], item));
        next = children.to_vec();
    }
    let root = taffy.new_with_children(root_style(200.0), &next).unwrap();
    taffy.compute_layout(root, Size::MAX_CONTENT).unwrap();
    let mut block_y = 0.0;
    for (index, (block, item)) in rows.iter().enumerate() {
        block_y += taffy.layout(*block).unwrap().location.y;
        let y = block_y + taffy.layout(*item).unwrap().location.y;
        assert_eq!(y, 40.0 * index as f32 + 30.0, "level {index}");
    }
}

/// The margins of the first blocks in a block are percentages of the width of the block each is in
#[test]
fn leading_margins_are_percentages_of_the_widths_of_their_blocks() {
    let mut taffy = new_test_tree();
    let margin = Rect { top: percent(0.1), ..Rect::zero() };
    let style = Style { display: Display::FlowRoot, margin, ..float_block(20.0, 30.0, Float::None) };
    let item = taffy.new_leaf(style).unwrap();
    let style = Style { size: Size { width: length(100.0), height: auto() }, ..float_block(0.0, 0.0, Float::None) };
    let block = taffy.new_with_children(style, &[item]).unwrap();
    let before = taffy.new_leaf(float_block(10.0, 25.0, Float::None)).unwrap();
    let places = beside_a_float(&mut taffy, &[before, block]);
    assert_eq!(places[1], (0.0, 35.0, 100.0));
    assert_eq!(taffy.layout(item).unwrap().location, Point { x: 80.0, y: 0.0 });
}

/// A negative margin of a first block that pulls its parent up beside a float, which ends above where
/// the parent would be, gives a cleared block in it clearance
#[test]
fn negative_leading_margins_pull_blocks_up_beside_floats() {
    let mut taffy = new_test_tree();
    let before = taffy.new_leaf(float_block(10.0, 50.0, Float::None)).unwrap();
    let margin = Rect { top: length(-20.0), ..Rect::zero() };
    let empty = taffy.new_leaf(Style { display: Display::Block, margin, ..Style::default() }).unwrap();
    let cleared = taffy.new_leaf(Style { clear: Clear::Left, ..float_block(200.0, 20.0, Float::None) }).unwrap();
    let block =
        taffy.new_with_children(Style { display: Display::Block, ..Style::default() }, &[empty, cleared]).unwrap();
    let places = beside_a_float(&mut taffy, &[before, block]);
    assert_eq!(places[1], (0.0, 30.0, 200.0));
    assert_eq!(taffy.layout(block).unwrap().size.height, 30.0);
    assert_eq!(taffy.layout(cleared).unwrap().location.y, 10.0);
}

fn block_with_margin(taffy: &mut TaffyTree<TestNodeContext>, height: f32, top: f32, clear: Clear) -> NodeId {
    let size = Size { width: auto(), height: length(height) };
    let margin = Rect { top: length(top), ..Rect::zero() };
    taffy.new_leaf(Style { display: Display::Block, size, margin, clear, ..Style::default() }).unwrap()
}

/// The y of `child` of `parent` in the root, of which `parent` is a child
fn y_in_root(taffy: &TaffyTree<TestNodeContext>, parent: NodeId, child: NodeId) -> f32 {
    taffy.layout(parent).unwrap().location.y + taffy.layout(child).unwrap().location.y
}

/// A block that clears a float after an empty block with a margin, the two in a block below the
/// float, goes below the float: the margin moves the place it would be at once
#[test]
fn cleared_block_after_an_empty_block_with_a_margin_goes_below_the_float() {
    let mut taffy = new_test_tree();
    let float = taffy.new_leaf(float_block(80.0, 40.0, Float::Left)).unwrap();
    let before = block_with_margin(&mut taffy, 10.0, 0.0, Clear::None);
    let empty = block_with_margin(&mut taffy, 0.0, 20.0, Clear::None);
    let cleared = block_with_margin(&mut taffy, 20.0, 0.0, Clear::Left);
    let block =
        taffy.new_with_children(Style { display: Display::Block, ..Style::default() }, &[empty, cleared]).unwrap();
    let root = taffy.new_with_children(root_style(200.0), &[float, before, block]).unwrap();
    taffy.compute_layout(root, Size::MAX_CONTENT).unwrap();
    // Firefox 162: 40 and 60
    assert_eq!(y_in_root(&taffy, block, cleared), 40.0);
    assert_eq!(taffy.layout(root).unwrap().size.height, 60.0);
}

/// A block that clears a float of the block it is in goes below that float, which goes below one of
/// the root it does not fit beside
#[test]
fn cleared_block_goes_below_a_float_of_its_parent() {
    let mut taffy = new_test_tree();
    let float = taffy.new_leaf(float_block(160.0, 20.0, Float::Left)).unwrap();
    let before = block_with_margin(&mut taffy, 10.0, 0.0, Clear::None);
    let inner = taffy.new_leaf(float_block(60.0, 25.0, Float::Right)).unwrap();
    let cleared = block_with_margin(&mut taffy, 15.0, 20.0, Clear::Right);
    let block =
        taffy.new_with_children(Style { display: Display::Block, ..Style::default() }, &[inner, cleared]).unwrap();
    let root = taffy.new_with_children(root_style(200.0), &[float, before, block]).unwrap();
    taffy.compute_layout(root, Size::MAX_CONTENT).unwrap();
    // Firefox 162: 20, 45 and 60
    assert_eq!(y_in_root(&taffy, block, inner), 20.0);
    assert_eq!(y_in_root(&taffy, block, cleared), 45.0);
    assert_eq!(taffy.layout(root).unwrap().size.height, 60.0);
}

/// A block that clears a float after an empty block, whose top margin its parent's takes out, has
/// clearance where it would be beside the float below the bottom margin of the empty block
#[test]
fn cleared_block_after_an_empty_block_is_tested_below_its_bottom_margin() {
    // Firefox 162: it stays at -5 beside a float up to 15 high, and goes below one 16 high
    for (height, y) in [(0.0, -5.0), (14.0, -5.0), (15.0, -5.0), (16.0, 16.0), (20.0, 20.0)] {
        let mut taffy = new_test_tree();
        let float = taffy.new_leaf(float_block(60.0, height, Float::Right)).unwrap();
        for wrapped in [false, true] {
            let mut taffy = new_test_tree();
            let float = taffy.new_leaf(float_block(60.0, height, Float::Right)).unwrap();
            let margin = Rect { top: length(-25.0), bottom: length(20.0), ..Rect::zero() };
            let mut empty = taffy.new_leaf(Style { display: Display::Block, margin, ..Style::default() }).unwrap();
            if wrapped {
                empty =
                    taffy.new_with_children(Style { display: Display::Block, ..Style::default() }, &[empty]).unwrap();
            }
            let cleared = block_with_margin(&mut taffy, 50.0, 0.0, Clear::Right);
            let margin = Rect { top: length(10.0), ..Rect::zero() };
            let style = Style { display: Display::Block, margin, ..Style::default() };
            let block = taffy.new_with_children(style, &[empty, cleared]).unwrap();
            let root = taffy.new_with_children(root_style(200.0), &[float, block]).unwrap();
            taffy.compute_layout(root, Size::MAX_CONTENT).unwrap();
            let case = format!("beside a float {height} high, wrapped: {wrapped}");
            assert_eq!(y_in_root(&taffy, block, cleared), y, "{case}");
            assert_eq!(taffy.layout(root).unwrap().size.height, y + 50.0, "{case}");
        }
    }
}

/// The margins of the blocks after an empty block at the top of a block collapse with its own, so that
/// what is in it goes around the floats below them
#[test]
fn blocks_go_around_floats_below_the_margins_after_an_empty_block() {
    let mut taffy = new_test_tree();
    let float = taffy.new_leaf(float_block(80.0, 40.0, Float::Left)).unwrap();
    let empty = taffy.new_leaf(Style { display: Display::Block, ..Style::default() }).unwrap();
    let inner = taffy.new_leaf(float_block(100.0, 10.0, Float::Left)).unwrap();
    let margin = Rect { top: length(50.0), ..Rect::zero() };
    let next =
        taffy.new_with_children(Style { display: Display::Block, margin, ..Style::default() }, &[inner]).unwrap();
    let block = taffy.new_with_children(Style { display: Display::Block, ..Style::default() }, &[empty, next]).unwrap();
    let root = taffy.new_with_children(root_style(200.0), &[float, block]).unwrap();
    taffy.compute_layout(root, Size::MAX_CONTENT).unwrap();
    assert_eq!(taffy.layout(block).unwrap().location.y, 50.0);
    assert_eq!(taffy.layout(inner).unwrap().location, Point { x: 0.0, y: 0.0 });
}

/// A block that clears a float, which its negative margin pulls it up beside after an empty block that is
/// below the float, has clearance
#[test]
fn cleared_block_pulled_up_after_an_empty_block_goes_below_the_float() {
    let mut taffy = new_test_tree();
    let float = taffy.new_leaf(float_block(80.0, 40.0, Float::Left)).unwrap();
    let before = block_with_margin(&mut taffy, 50.0, 0.0, Clear::None);
    let empty = taffy.new_leaf(Style { display: Display::Block, ..Style::default() }).unwrap();
    let cleared = block_with_margin(&mut taffy, 10.0, -20.0, Clear::Left);
    let block =
        taffy.new_with_children(Style { display: Display::Block, ..Style::default() }, &[empty, cleared]).unwrap();
    let root = taffy.new_with_children(root_style(200.0), &[float, before, block]).unwrap();
    taffy.compute_layout(root, Size::MAX_CONTENT).unwrap();
    // Firefox 162: 50, 50 and 60
    assert_eq!(taffy.layout(block).unwrap().location.y, 50.0);
    assert_eq!(y_in_root(&taffy, block, cleared), 50.0);
    assert_eq!(taffy.layout(root).unwrap().size.height, 60.0);
}

/// The margins of the first blocks in a block with an `aspect-ratio` collapse with its own, so that what is
/// in them goes around the floats below these margins
#[test]
fn blocks_go_around_floats_below_the_margins_in_a_block_with_a_ratio() {
    let mut taffy = new_test_tree();
    let float = taffy.new_leaf(float_block(80.0, 40.0, Float::Left)).unwrap();
    let inner = taffy.new_leaf(float_block(100.0, 10.0, Float::Left)).unwrap();
    let margin = Rect { top: length(50.0), ..Rect::zero() };
    let first =
        taffy.new_with_children(Style { display: Display::Block, margin, ..Style::default() }, &[inner]).unwrap();
    let style = Style { display: Display::Block, aspect_ratio: Some(16.0 / 9.0), ..Style::default() };
    let ratio = taffy.new_with_children(style, &[first]).unwrap();
    let block = taffy.new_with_children(Style { display: Display::Block, ..Style::default() }, &[ratio]).unwrap();
    let root = taffy.new_with_children(root_style(200.0), &[float, block]).unwrap();
    taffy.compute_layout(root, Size::MAX_CONTENT).unwrap();
    assert_eq!(taffy.layout(block).unwrap().location.y, 50.0);
    assert_eq!(taffy.layout(inner).unwrap().location, Point { x: 0.0, y: 0.0 });
}

/// A block whose layout found a block at its top to have clearance is laid out anew when the float goes
#[test]
fn cleared_block_comes_back_up_when_the_float_goes() {
    let mut taffy = new_test_tree();
    let float = taffy.new_leaf(float_block(80.0, 40.0, Float::Left)).unwrap();
    let empty = block_with_margin(&mut taffy, 0.0, 50.0, Clear::None);
    let cleared = block_with_margin(&mut taffy, 15.0, -30.0, Clear::Left);
    let block =
        taffy.new_with_children(Style { display: Display::Block, ..Style::default() }, &[empty, cleared]).unwrap();
    let root = taffy.new_with_children(root_style(200.0), &[float, block]).unwrap();
    taffy.compute_layout(root, Size::MAX_CONTENT).unwrap();
    assert_eq!(y_in_root(&taffy, block, cleared), 50.0);
    taffy.remove_child(root, float).unwrap();
    taffy.compute_layout(root, Size::MAX_CONTENT).unwrap();
    // Firefox 162: 20 and 35
    assert_eq!(y_in_root(&taffy, block, cleared), 20.0);
    assert_eq!(taffy.layout(root).unwrap().size.height, 35.0);
}

/// A float beside a box that avoids it counts with the box in what the content makes of a width
#[test]
fn floats_and_the_boxes_beside_them_add_up_in_intrinsic_widths() {
    for (display, clear, width) in [
        (Display::FlowRoot, Clear::None, 130.0),
        (Display::FlowRoot, Clear::Left, 80.0),
        (Display::FlowRoot, Clear::Right, 130.0),
        (Display::Block, Clear::None, 80.0),
    ] {
        let mut taffy = new_test_tree();
        let float = taffy.new_leaf(float_block(80.0, 40.0, Float::Left)).unwrap();
        let item = taffy.new_leaf(Style { display, clear, ..float_block(50.0, 30.0, Float::None) }).unwrap();
        let shrunk = taffy
            .new_with_children(
                Style { display: Display::Block, float: Float::Left, ..Default::default() },
                &[float, item],
            )
            .unwrap();
        let root = taffy.new_with_children(root_style(200.0), &[shrunk]).unwrap();
        taffy.compute_layout(root, Size::MAX_CONTENT).unwrap();
        assert_eq!(taffy.layout(shrunk).unwrap().size.width, width, "{display:?} {clear:?}");
    }
}

/// A float that clears one side goes right below the floats there, beside a taller one of the other
/// side that begins above it
#[test]
fn clearing_float_goes_beside_a_taller_float_of_the_other_side() {
    for (clear, width, position) in [
        (Clear::Left, 60.0, (0.0, 20.0)),
        (Clear::Right, 60.0, (0.0, 50.0)),
        (Clear::Both, 60.0, (0.0, 50.0)),
        (Clear::Left, 150.0, (0.0, 50.0)),
    ] {
        let mut taffy = new_test_tree();
        let left = taffy.new_leaf(float_block(60.0, 20.0, Float::Left)).unwrap();
        let right = taffy.new_leaf(float_block(90.0, 50.0, Float::Right)).unwrap();
        let cleared = taffy.new_leaf(Style { clear, ..float_block(width, 20.0, Float::Left) }).unwrap();
        let root = taffy.new_with_children(root_style(200.0), &[left, right, cleared]).unwrap();
        taffy.compute_layout(root, Size::MAX_CONTENT).unwrap();
        let location = taffy.layout(cleared).unwrap().location;
        assert_eq!((location.x, location.y), position, "{clear:?} {width}");
    }
}

/// A float without width or height, as of a full-width one with `margin-right: -100%`, limits
/// nothing, but goes below the floats it does not fit beside itself
#[test]
fn empty_floats_limit_nothing_and_go_where_they_fit() {
    for (width, height, margin, position) in
        [(0.0, 50.0, 0.0, (60.0, 0.0)), (200.0, 50.0, -200.0, (60.0, 0.0)), (150.0, 0.0, 0.0, (0.0, 20.0))]
    {
        let mut taffy = new_test_tree();
        let first = taffy.new_leaf(float_block(60.0, 20.0, Float::Left)).unwrap();
        let margin = Rect { left: zero(), right: length(margin), top: zero(), bottom: zero() };
        let empty = taffy.new_leaf(Style { margin, ..float_block(width, height, Float::Left) }).unwrap();
        let last = taffy.new_leaf(float_block(200.0, 10.0, Float::Left)).unwrap();
        let root = taffy.new_with_children(root_style(200.0), &[first, empty, last]).unwrap();
        taffy.compute_layout(root, Size::MAX_CONTENT).unwrap();
        let place = |node| {
            let location = taffy.layout(node).unwrap().location;
            (location.x, location.y)
        };
        assert_eq!((place(empty), place(last)), (position, (0.0, 20.0)), "{width} {height}");
    }
}
