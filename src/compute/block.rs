//! Computes the CSS block layout algorithm in the case that the block container being laid out contains only block-level boxes
use crate::geometry::{Line, Point, Rect, Size};
use crate::style::{
    AlignContent, AlignContentKeyword, AlignItems, AlignItemsKeyword, AlignSelf, AlignmentSafety, AvailableSpace,
    CoreStyle, LengthPercentageAuto, Overflow, Position,
};
use crate::style_helpers::TaffyMaxContent;
use crate::tree::{
    AxisStaticPosition, LayoutPartialTree, LayoutPartialTreeExt, NodeId, OofCandidate, OofCandidates,
    OofPositioningArea,
};
use crate::tree::{Baselines, CollapsibleMarginSet, Layout, LayoutInput, LayoutOutput, RunMode, SizingMode};
use crate::util::debug::debug_log;
use crate::util::sys::f32_max;
use crate::util::sys::Vec;
use crate::util::MaybeMath;
use crate::util::{MaybeResolve, ResolveOrZero};
use crate::{
    BlockContainerStyle, BlockItemStyle, BoxGenerationMode, BoxSizing, Contain, Dimension, Direction,
    LayoutBlockContainer, RequestedAxis, TextAlign,
};

#[cfg(feature = "float_layout")]
use super::float::{ContentSlot, FloatBand, FloatContext, FloatIntrinsicWidthCalculator, FIT_TOLERANCE};
#[cfg(feature = "float_layout")]
use crate::{Clear, Float, FloatDirection};

/// Compute the block-axis offset that `align-content` applies to the in-flow content of a block
/// container, given the free space between the container's content box and its content.
///
/// The entire stack of in-flow content is treated as a single alignment subject, so the
/// distribution keywords (`space-*`, `stretch`) invoke their single-subject fallbacks. This is
/// used both by block layout and by inline formatting contexts (line boxes) which are laid out
/// externally to Taffy.
pub fn compute_block_align_content_offset(align_content: AlignContent, free_space: f32) -> f32 {
    let keyword = apply_alignment_fallback(free_space, 1, align_content);
    compute_alignment_offset(free_space, 1, 0.0, keyword, false, true)
}

/// Context for positioning Block and Float boxes within a Block Formatting Context
pub struct BlockFormattingContext {
    /// The float positioning context that handles positioning floats within this Block Formatting Context
    #[cfg(feature = "float_layout")]
    float_context: FloatContext,
    /// The item that a layout with [`TopClearance::Sought`] found to have clearance, which ended it
    #[cfg(feature = "float_layout")]
    found_clearance: Option<NodeId>,
}

/// Which of the first items in a block has clearance, or is moved below a float that it avoids. The
/// margins of the block collapse with those of the items before it only.
#[cfg(feature = "float_layout")]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TopClearance {
    /// None, as far as known: the layout ends at the first that turns out to have it
    Sought,
    /// This one, or none
    Decided(Option<NodeId>),
}

#[cfg(feature = "float_layout")]
impl TopClearance {
    /// Whether it is known to be that of `item`
    fn is_of(self, item: NodeId) -> bool {
        self == Self::Decided(Some(item))
    }
}

impl Default for BlockFormattingContext {
    fn default() -> Self {
        Self {
            #[cfg(feature = "float_layout")]
            float_context: FloatContext::new(),
            #[cfg(feature = "float_layout")]
            found_clearance: None,
        }
    }
}

impl BlockFormattingContext {
    /// Create a new `BlockFormattingContext` with the specified width constraint
    pub fn new() -> Self {
        Default::default()
    }

    /// Create an initial `BlockContext` for this `BlockFormattingContext`
    pub fn root_block_context(&mut self) -> BlockContext<'_> {
        BlockContext {
            bfc: self,
            y_offset: 0.0,
            insets: [0.0, 0.0],
            content_box_insets: [0.0, 0.0],
            float_content_contribution: f32::NEG_INFINITY,
            is_root: true,
            #[cfg(feature = "float_layout")]
            top_clearance: TopClearance::Decided(None),
        }
    }
}

/// A mark of how many floats a Block Formatting Context held when it was taken.
/// See [`BlockContext::float_mark`].
#[cfg(feature = "float_layout")]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FloatMark {
    /// The number of left floats
    left: usize,
    /// The number of right floats
    right: usize,
}

/// Context for each individual Block within a Block Formatting Context
///
/// Contains a mutable reference to the BlockFormattingContext + block-specific data
pub struct BlockContext<'bfc> {
    /// A mutable reference to the root BlockFormatttingContext that this BlockContext belongs to
    bfc: &'bfc mut BlockFormattingContext,
    /// The y-offset of the border-top of the block node, relative to the to the border-top of the
    /// root node of the Block Formatting Context it belongs to.
    y_offset: f32,
    /// The x-inset of the border-box in from each side of the block node, relative to the root node of the Block Formatting Context it belongs to.
    insets: [f32; 2],
    /// The x-insets of the content box
    content_box_insets: [f32; 2],
    /// The height that floats take up in the element (`f32::NEG_INFINITY` if the element's
    /// subtree does not contain any floats)
    float_content_contribution: f32,
    /// Whether the node is the root of the Block Formatting Context is belongs to.
    is_root: bool,
    /// What is known of the clearance of the items whose margins collapse with the top of the block.
    /// `y_offset` is below all these margins, down to those of the item that has it.
    #[cfg(feature = "float_layout")]
    top_clearance: TopClearance,
}

impl BlockContext<'_> {
    /// Create a sub-`BlockContext` for a child block node
    pub fn sub_context(&mut self, additional_y_offset: f32, insets: [f32; 2]) -> BlockContext<'_> {
        let insets = [self.insets[0] + insets[0], self.insets[1] + insets[1]];
        BlockContext {
            bfc: self.bfc,
            y_offset: self.y_offset + additional_y_offset,
            insets,
            content_box_insets: insets,
            float_content_contribution: f32::NEG_INFINITY,
            is_root: false,
            #[cfg(feature = "float_layout")]
            top_clearance: TopClearance::Decided(None),
        }
    }

    /// Returns whether this block is the root block of it's Block Formatting Context
    pub fn is_bfc_root(&self) -> bool {
        self.is_root
    }
}

#[cfg(feature = "float_layout")]
impl BlockContext<'_> {
    /// Set the width of the overall Block Formatting Context. This is used to resolve positions
    /// that are relative to the right of the context such as right-floated boxes.
    ///
    /// Sub-blocks within a Block Formatting Context should use the `Self::sub_context` method to create
    /// a sub-`BlockContext` with `insets` instead.
    pub fn set_width(&mut self, available_width: f32) {
        self.bfc.float_context.set_width(available_width);
    }

    /// Set the x-axis content-box insets of the `BlockContext`. These are the difference between the border-box
    /// and the content-box of the box (padding + border + scrollbar_gutter).
    pub fn apply_content_box_inset(&mut self, content_box_x_insets: [f32; 2]) {
        self.content_box_insets[0] = self.insets[0] + content_box_x_insets[0];
        self.content_box_insets[1] = self.insets[1] + content_box_x_insets[1];
    }

    /// Whether the float context contains any floats
    #[inline(always)]
    pub fn has_floats(&self) -> bool {
        self.bfc.float_context.has_floats()
    }

    /// Whether the float context contains any floats that extend to or below min_y
    #[inline(always)]
    pub fn has_active_floats(&self, min_y: f32) -> bool {
        self.bfc.float_context.has_active_floats(min_y + self.y_offset)
    }

    /// Position a floated box with the context. `id` identifies the box in [`Self::floats_placed_since`].
    pub fn place_floated_box(
        &mut self,
        id: u64,
        floated_box: Size<f32>,
        min_y: f32,
        direction: FloatDirection,
        clear: Clear,
    ) -> Point<f32> {
        let mut pos = self.bfc.float_context.place_floated_box(
            id,
            floated_box,
            min_y + self.y_offset,
            self.content_box_insets,
            direction,
            clear,
        );
        pos.y -= self.y_offset;
        pos.x -= self.insets[0];

        self.float_content_contribution = self.float_content_contribution.max(pos.y + floated_box.height);

        pos
    }

    /// A mark of the floats placed in the Block Formatting Context so far, for [`Self::floats_placed_since`]
    pub fn float_mark(&self) -> FloatMark {
        let float_context = &self.bfc.float_context;
        FloatMark { left: float_context.left_floats().len(), right: float_context.right_floats().len() }
    }

    /// The id and position of each floated box placed since `mark` was taken: left floats in the
    /// order they were placed, then right floats. Positions are relative to this block, as
    /// returned by [`Self::place_floated_box`].
    pub fn floats_placed_since(&self, mark: FloatMark) -> impl Iterator<Item = (u64, Point<f32>)> + '_ {
        let float_context = &self.bfc.float_context;
        let left = float_context.left_floats()[mark.left..].iter().map(|placed| (placed, FloatDirection::Left));
        let right = float_context.right_floats()[mark.right..].iter().map(|placed| (placed, FloatDirection::Right));
        left.chain(right).map(move |(placed, direction)| {
            let pos = float_context.placed_position(placed, direction);
            (placed.id, Point { x: pos.x - self.insets[0], y: pos.y - self.y_offset })
        })
    }

    /// Search a space suitable for laying out non-floated content into
    pub fn find_content_slot(&self, min_y: f32, clear: Clear, after: Option<usize>) -> ContentSlot {
        let mut slot =
            self.bfc.float_context.find_content_slot(min_y + self.y_offset, self.content_box_insets, clear, after);
        slot.y -= self.y_offset;
        slot.x -= self.insets[0];
        slot
    }

    /// What the floats leave of the block's content box from `y` on, over `height`, else down to
    /// where the floats beside it change
    fn float_band(&self, y: f32, height: Option<f32>) -> FloatBand {
        let mut band = self.bfc.float_context.float_band(y + self.y_offset, height, self.content_box_insets);
        band.bottom -= self.y_offset;
        band
    }

    /// Get the bottom of lowest relevant float for the specific clear property
    pub fn cleared_threshold(&self, clear: Clear) -> Option<f32> {
        self.bfc.float_context.cleared_threshold(clear).map(|threshold| threshold - self.y_offset)
    }

    /// Whether the layout of the block ended early, where an item at its top was found to have
    /// clearance. The output of such a layout means nothing.
    pub fn is_cut_short(&self) -> bool {
        self.bfc.found_clearance.is_some()
    }

    /// Whether the layout of the block depends on what its parent knows of the clearance of the items at
    /// its top: such a layout is not one to keep
    pub fn depends_on_top_clearance(&self) -> bool {
        self.top_clearance != TopClearance::Decided(None)
    }

    /// Update the height that descendent floats consume with the height that floats consume
    /// within a particular child (`child_contribution` is relative to this block's border-top)
    pub fn add_child_floated_content_height_contribution(&mut self, child_contribution: f32) {
        self.float_content_contribution = self.float_content_contribution.max(child_contribution);
    }

    /// Returns the height that descendent floats consume
    pub fn floated_content_height_contribution(&self) -> f32 {
        self.float_content_contribution
    }
}

#[cfg(not(feature = "float_layout"))]
impl BlockContext<'_> {
    #[inline(always)]
    /// Returns the height that descendent floats consume (always 0.0 when the float feature is disabled)
    fn float_content_contribution(&self) -> f32 {
        0.0
    }
}

use super::common::alignment::{
    apply_alignment_fallback, centered_offset, child_first_baseline, compute_alignment_offset,
};
#[cfg(feature = "content_size")]
use super::common::scrollable_overflow::compute_scrollable_overflow_contribution;
use super::common::sizing_keyword::{resolve_sizing_keyword, SizingKeywordResolution};

/// Per-child data that is accumulated and modified over the course of the layout algorithm
struct BlockItem {
    /// The identifier for the associated node
    node_id: NodeId,

    /// The "source order" of the item. This is the index of the item within the children iterator,
    /// and controls the order in which the nodes are placed
    order: u32,

    /// Items that are tables don't have stretch sizing applied to them
    is_table: bool,

    /// Compressible replaced items resolve an auto width to their intrinsic size rather than
    /// being stretch-sized <https://www.w3.org/TR/CSS22/visudet.html#block-replaced-width>
    is_compressible_replaced: bool,

    /// Whether the child is a non-independent block or inline node: its content goes around the
    /// floats of the formatting context, which the box itself avoids otherwise
    /// <https://www.w3.org/TR/CSS22/visuren.html#bfc-next-to-float>
    is_in_same_bfc: bool,

    #[cfg(feature = "float_layout")]
    /// The `float` style of the node
    float: Float,
    #[cfg(feature = "float_layout")]
    /// The `clear` style of the node
    clear: Clear,

    /// The size style of this item. Used to detect and resolve sizing keywords
    /// (`min-content`, `max-content`, `fit-content`, `fit-content(...)`, and `stretch`).
    /// In the height (block) axis only `stretch` requires resolution: the intrinsic sizing
    /// keywords are all equal to the content size, which is what an auto height already
    /// resolves to.
    size_style: Size<Dimension>,

    /// The base size of this item
    size: Size<Option<f32>>,
    /// The minimum allowable size of this item
    min_size: Size<Option<f32>>,
    /// The maximum allowable size of this item
    max_size: Size<Option<f32>>,

    /// The overflow style of the item
    overflow: Point<Overflow>,
    /// The contain style of the item
    contain: Contain,
    /// The width of the item's scrollbars (if it has scrollbars)
    scrollbar_width: f32,

    /// The position style of the item
    position: Position,
    /// The `direction` style of the item (used to resolve `self-start`/`self-end`)
    direction: Direction,
    /// The `align-self` style of the item (used to derive the static position of out-of-flow items)
    align_self: Option<AlignSelf>,
    /// The `justify-self` style of the item (used to align in-flow items and to derive the static position of
    /// out-of-flow items)
    justify_self: Option<AlignSelf>,
    /// The final offset of this item
    inset: Rect<LengthPercentageAuto>,
    /// The margin of this item
    margin: Rect<LengthPercentageAuto>,
    /// The margin of this item
    padding: Rect<f32>,
    /// The margin of this item
    border: Rect<f32>,
    /// The sum of padding and border for this item
    padding_border_sum: Size<f32>,

    /// The computed border box size of this item
    computed_size: Size<f32>,
    /// The computed "static position" of this item. The static position is the position
    /// taking into account padding, border, margins, and scrollbar_gutters but not inset
    static_position: Point<f32>,
    /// Whether margins can be collapsed through this item
    can_be_collapsed_through: bool,

    /// Pending layout for in-flow non-floated items. Held back from `set_unrounded_layout` so the
    /// post-loop `align-content` pass in `compute_inner` can shift `location.y` before commit.
    final_layout: Option<Layout>,

    /// Out-of-flow candidates bubbled out of this (in-flow) item's subtree. Anchors are relative
    /// to the item's border box until they are translated at merge time.
    oof_candidates: OofCandidates,
}

/// The distance of an in-flow block from the left of the `free_x_space` around it, which its container's
/// legacy `text-align` distributes, else leaves at its end side
fn legacy_alignment_offset(text_align: TextAlign, direction: Direction, free_x_space: f32) -> f32 {
    match (text_align, direction) {
        (TextAlign::LegacyLeft, _) | (TextAlign::Auto, Direction::Ltr) => 0.0,
        (TextAlign::LegacyRight, _) | (TextAlign::Auto, Direction::Rtl) => free_x_space,
        (TextAlign::LegacyCenter, _) => centered_offset(free_x_space, direction.is_rtl()),
    }
}

/// Computes the layout of [`LayoutPartialTree`] according to the block layout algorithm
pub fn compute_block_layout(
    tree: &mut impl LayoutBlockContainer,
    node_id: NodeId,
    inputs: LayoutInput,
    block_ctx: Option<&mut BlockContext<'_>>,
) -> LayoutOutput {
    let LayoutInput { known_dimensions, parent_size, run_mode, .. } = inputs;
    let style = tree.get_block_container_style(node_id);

    // Pull these out earlier to avoid borrowing issues
    let overflow = style.overflow();
    let is_scroll_container = overflow.x.is_scroll_container() || overflow.y.is_scroll_container();
    let contain = style.contain();
    // css-align-3 §5.1.1: a non-`normal` `align-content` makes a block container establish an
    // independent formatting context. <https://drafts.csswg.org/css-align-3/#distribution-block>
    // Layout and paint containment also establish an independent formatting context.
    // <https://drafts.csswg.org/css-contain-2/#containment-layout>
    let establishes_new_bfc = is_scroll_container
        || style.align_content().keyword != AlignContentKeyword::Normal
        || contain.establishes_independent_formatting_context();
    let aspect_ratio = style.aspect_ratio();
    let padding = style.padding().resolve_or_zero(parent_size.width, |val, basis| tree.calc(val, basis));
    let border = style.border().resolve_or_zero(parent_size.width, |val, basis| tree.calc(val, basis));
    let padding_border_size = (padding + border).sum_axes();
    let box_sizing_adjustment =
        if style.box_sizing() == BoxSizing::ContentBox { padding_border_size } else { Size::ZERO };

    let min_size = style
        .min_size()
        .maybe_resolve(parent_size, |val, basis| tree.calc(val, basis))
        .maybe_apply_aspect_ratio(aspect_ratio)
        .maybe_add(box_sizing_adjustment);
    let max_size = style
        .max_size()
        .maybe_resolve(parent_size, |val, basis| tree.calc(val, basis))
        .maybe_apply_aspect_ratio(aspect_ratio)
        .maybe_add(box_sizing_adjustment);
    let clamped_style_size = if inputs.sizing_mode == SizingMode::InherentSize {
        style
            .size()
            .maybe_resolve(parent_size, |val, basis| tree.calc(val, basis))
            .maybe_apply_aspect_ratio(aspect_ratio)
            .maybe_add(box_sizing_adjustment)
            .maybe_clamp(min_size, max_size)
    } else {
        Size::NONE
    };

    drop(style);

    // If both min and max in a given axis are set and max <= min then this determines the size in that axis
    let min_max_definite_size = min_size.zip_map(max_size, |min, max| match (min, max) {
        (Some(min), Some(max)) if max <= min => Some(min),
        _ => None,
    });

    let styled_based_known_dimensions =
        known_dimensions.or(min_max_definite_size).or(clamped_style_size).maybe_max(padding_border_size);

    // Margins of children can collapse through the top edge of a box of any height, and their floats
    // reach out of it, when it is in its parent's formatting context. Its parent measures itself by both.
    let reaches_parent_bfc = block_ctx.is_some()
        && !establishes_new_bfc
        && tree.child_count(node_id) > 0
        && ((padding.top == 0.0 && border.top == 0.0) || tree.may_hold_floats(node_id));

    // Short-circuit layout if the container's size is fully determined by the container's size and the run mode
    // is ComputeSize (and thus the container's size is all that we're interested in)
    if run_mode == RunMode::ComputeSize {
        if let Size { width: Some(width), height: Some(height) } = styled_based_known_dimensions {
            if !reaches_parent_bfc || inputs.axis == RequestedAxis::Horizontal {
                return LayoutOutput::from_outer_size(Size { width, height });
            }
        }

        // We can also short-circuit if the width is known and only the width has been requested.
        if inputs.axis == RequestedAxis::Horizontal {
            if let Some(width) = styled_based_known_dimensions.width {
                return LayoutOutput::from_outer_size(Size { width, height: 0.0 });
            }
        }
    }

    // Unwrap the block formatting context if one was passed, or else create a new one
    debug_log!("BLOCK");
    let mut output = match block_ctx {
        Some(inherited_bfc) if !establishes_new_bfc => compute_inner(
            tree,
            node_id,
            LayoutInput { known_dimensions: styled_based_known_dimensions, ..inputs },
            inherited_bfc,
        ),
        _ => {
            let mut root_bfc = BlockFormattingContext::new();
            let mut root_ctx = root_bfc.root_block_context();
            compute_inner(
                tree,
                node_id,
                LayoutInput { known_dimensions: styled_based_known_dimensions, ..inputs },
                &mut root_ctx,
            )
        }
    };

    // Layout containment suppresses the box's baseline for baseline-alignment purposes
    if contain.suppresses_baseline() {
        output.baselines = Baselines::NONE;
    }

    output
}

/// Computes the layout of [`LayoutBlockContainer`] according to the block layout algorithm
fn compute_inner(
    tree: &mut impl LayoutBlockContainer,
    node_id: NodeId,
    inputs: LayoutInput,
    #[allow(unused_mut)] mut block_ctx: &mut BlockContext<'_>,
) -> LayoutOutput {
    let LayoutInput {
        known_dimensions, parent_size, available_space, run_mode, vertical_margins_are_collapsible, ..
    } = inputs;

    let style = tree.get_block_container_style(node_id);
    let raw_padding = style.padding();
    let raw_border = style.border();
    let aspect_ratio = style.aspect_ratio();
    let padding = raw_padding.resolve_or_zero(parent_size.width, |val, basis| tree.calc(val, basis));
    let border = raw_border.resolve_or_zero(parent_size.width, |val, basis| tree.calc(val, basis));
    let direction = style.direction();

    // Scrollbar gutters are reserved when the `overflow` property is set to `Overflow::Scroll`.
    // However, the axis are switched (transposed) because a node that scrolls vertically needs
    // *horizontal* space to be reserved for a scrollbar
    let scrollbar_gutter = {
        let offsets = style.overflow().transpose().map(|overflow| match overflow {
            Overflow::Scroll => style.scrollbar_width(),
            _ => 0.0,
        });
        match direction {
            Direction::Ltr => Rect { top: 0.0, left: 0.0, right: offsets.x, bottom: offsets.y },
            Direction::Rtl => Rect { top: 0.0, left: offsets.x, right: 0.0, bottom: offsets.y },
        }
    };
    let padding_border = padding + border;
    let padding_border_size = padding_border.sum_axes();
    let content_box_inset = padding_border + scrollbar_gutter;

    // Apply content box inset
    #[cfg(feature = "float_layout")]
    block_ctx.apply_content_box_inset([content_box_inset.left, content_box_inset.right]);

    let box_sizing_adjustment =
        if style.box_sizing() == BoxSizing::ContentBox { padding_border_size } else { Size::ZERO };
    let size = style
        .size()
        .maybe_resolve(parent_size, |val, basis| tree.calc(val, basis))
        .maybe_apply_aspect_ratio(aspect_ratio)
        .maybe_add(box_sizing_adjustment);
    let min_size = style
        .min_size()
        .maybe_resolve(parent_size, |val, basis| tree.calc(val, basis))
        .maybe_apply_aspect_ratio(aspect_ratio)
        .maybe_add(box_sizing_adjustment);
    let max_size = style
        .max_size()
        .maybe_resolve(parent_size, |val, basis| tree.calc(val, basis))
        .maybe_apply_aspect_ratio(aspect_ratio)
        .maybe_add(box_sizing_adjustment);

    let known_dimensions = known_with_ratio(known_dimensions, aspect_ratio, min_size, max_size);
    let percentage_basis_dimensions = Size {
        width: known_dimensions.width,
        height: known_dimensions.height.filter(|_| inputs.known_dimensions_are_definite.height),
    };
    let container_content_box_size = percentage_basis_dimensions.maybe_sub(content_box_inset.sum_axes());

    let overflow = style.overflow();
    let is_scroll_container = overflow.x.is_scroll_container() || overflow.y.is_scroll_container();
    let establishes_new_bfc = establishes_new_bfc(&style);

    // Determine margin collapsing behaviour
    //
    // Whether a child's margins could collapse through each of this box's block-axis edges: the
    // box does not establish a new BFC and has neither border nor padding on that side.
    let children_margins_adjoin_own_edges = Line {
        start: vertical_margins_are_collapsible.start
            && !establishes_new_bfc
            && !style.position().is_out_of_flow()
            && padding.top == 0.0
            && border.top == 0.0,
        end: vertical_margins_are_collapsible.end
            && !establishes_new_bfc
            && !style.position().is_out_of_flow()
            && padding.bottom == 0.0
            && border.bottom == 0.0,
    };
    let own_margins_collapse_with_children = Line {
        start: children_margins_adjoin_own_edges.start,
        end: children_margins_adjoin_own_edges.end && size.height.is_none(),
    };
    let has_styles_preventing_being_collapsed_through =
        block_ctx.is_bfc_root() || prevents_collapsing_through(tree, node_id, &style, padding, border);

    let text_align = style.text_align();
    let align_content = style.align_content();
    let justify_items = style.justify_items();
    drop(style);

    // 1. Generate items
    let (mut items, has_width_percentages) = generate_item_list(tree, node_id, container_content_box_size);

    // 2. Compute container width
    let container_outer_width = known_dimensions.width.unwrap_or_else(|| {
        let available_width = available_space.width.maybe_sub(content_box_inset.horizontal_axis_sum());
        let intrinsic_width = determine_content_based_container_width(tree, &items, available_width)
            + content_box_inset.horizontal_axis_sum();
        intrinsic_width.maybe_clamp(min_size.width, max_size.width).maybe_max(Some(padding_border_size.width))
    });

    // If computing size and both dimensions known, only what the parent's formatting context takes of
    // the children is left to find: their floats, and the margins that leave the box at its top
    let only_leaving = run_mode == RunMode::ComputeSize && known_dimensions.height.is_some();
    if let (true, true, Some(container_outer_height)) = (only_leaving, block_ctx.is_bfc_root(), known_dimensions.height)
    {
        return LayoutOutput::from_outer_size(Size { width: container_outer_width, height: container_outer_height });
    }
    let only_top_margin = only_leaving && !own_margins_collapse_with_children.end && !tree.may_hold_floats(node_id);

    // We can also short-circuit if the width is known and only the width has been requested.
    if run_mode == RunMode::ComputeSize && inputs.axis == RequestedAxis::Horizontal {
        return LayoutOutput::from_outer_size(Size { width: container_outer_width, height: 0.0 });
    }

    // Percentages of a width that the items themselves give the container are known from here on
    if known_dimensions.width.is_none() && has_width_percentages {
        let width = (container_outer_width - content_box_inset.horizontal_axis_sum()).max(0.0);
        (items, _) = generate_item_list(tree, node_id, Size { width: Some(width), ..container_content_box_size });
    }

    let container_percentage_resolution_height = children_percentage_height(
        percentage_basis_dimensions.height,
        size.height,
        min_size.height,
        inputs.sizing_mode,
    );

    // 3. Perform final item layout and return content height
    //
    // Percentage padding and borders resolve against the *containing block's* width
    // (`parent_size`), not the box's own width. These only differ when the box has a
    // non-stretch width. Fall back to the box's own width when the parent size is
    // unknown (e.g. at the root of the layout tree).
    let percentage_resolution_width = parent_size.width.unwrap_or(container_outer_width);
    let resolved_padding =
        raw_padding.resolve_or_zero(Some(percentage_resolution_width), |val, basis| tree.calc(val, basis));
    let resolved_border =
        raw_border.resolve_or_zero(Some(percentage_resolution_width), |val, basis| tree.calc(val, basis));
    let resolved_content_box_inset = resolved_padding + resolved_border + scrollbar_gutter;
    #[cfg_attr(not(feature = "content_size"), allow(unused_mut))]
    let (
        mut inflow_overflow_rect,
        mut intrinsic_outer_height,
        first_child_top_margin_set,
        last_child_bottom_margin_set,
        mut first_baseline,
    ) = perform_final_layout_on_in_flow_children(
        tree,
        run_mode,
        &mut items,
        container_outer_width,
        container_percentage_resolution_height,
        content_box_inset,
        resolved_content_box_inset,
        resolved_border,
        text_align,
        justify_items,
        direction,
        own_margins_collapse_with_children,
        children_margins_adjoin_own_edges,
        only_top_margin,
        #[cfg(feature = "content_size")]
        is_scroll_container,
        block_ctx,
    );

    // The layout ended where it found clearance: the block is laid out again
    #[cfg(feature = "float_layout")]
    if block_ctx.is_cut_short() {
        return LayoutOutput::HIDDEN;
    }

    // Root BFCs contain floats
    #[cfg(feature = "float_layout")]
    if block_ctx.is_bfc_root() || establishes_new_bfc {
        intrinsic_outer_height =
            intrinsic_outer_height.max(block_ctx.floated_content_height_contribution() + content_box_inset.bottom);
    }

    let container_outer_height = known_dimensions
        .height
        .unwrap_or(intrinsic_outer_height.maybe_clamp(min_size.height, max_size.height))
        .maybe_max(Some(padding_border_size.height));
    let final_outer_size = Size { width: container_outer_width, height: container_outer_height };

    // CSS2 §8.3.1: the bottom margin of a block with `height: auto` collapses with its last
    // in-flow child's bottom margin only if the box's `min-height` is less than the box's
    // used height. When `min-height` determines the used height, the last child's bottom
    // margin no longer adjoins the box's bottom edge, so it stays inside the box instead of
    // collapsing with the box's own bottom margin. (`max-height` has no such effect.)
    let height_constrained_by_min_height = matches!(min_size.height, Some(h) if h > 0.0 && h >= container_outer_height);
    let own_bottom_margin_collapses_with_children =
        own_margins_collapse_with_children.end && !height_constrained_by_min_height;

    // Apply `align-content` to in-flow non-floated items if requested. The per-item layouts were
    // held back in `item.final_layout` so that this step can shift `location.y` before tree commit.
    //
    // For block layout the entire stack of in-flow children is treated as a single alignment
    // subject. That means distribution keywords (`space-between`, `space-around`,
    // `space-evenly`, `stretch`) must invoke the single-subject fallback unconditionally —
    // which is what passing `num_items = 1` to `apply_alignment_fallback` does. The whole
    // group then shifts by one offset, with zero inter-item gap.
    if align_content.keyword != AlignContentKeyword::Normal {
        let container_inner_height = container_outer_height - resolved_content_box_inset.vertical_axis_sum();
        let inflow_content_height = intrinsic_outer_height - resolved_content_box_inset.vertical_axis_sum();
        let free_space = container_inner_height - inflow_content_height;
        let group_offset = compute_block_align_content_offset(align_content, free_space);
        first_baseline = first_baseline.map(|baseline| baseline + group_offset);
        for item in items.iter_mut() {
            if let Some(layout) = item.final_layout.as_mut() {
                layout.location.y += group_offset;
            }
            // The static positions of out-of-flow children move with the in-flow content
            if item.position.is_out_of_flow() {
                item.static_position.y += group_offset;
            }
        }
        let any_in_flow = items.iter().any(|item| item.final_layout.is_some());
        if any_in_flow {
            #[cfg(feature = "content_size")]
            {
                inflow_overflow_rect = Rect::ZERO;
                for item in items.iter() {
                    if let Some(layout) = item.final_layout.as_ref() {
                        let contribution_location = if direction.is_rtl() {
                            Point {
                                x: container_outer_width
                                    - (layout.location.x + layout.size.width)
                                    - resolved_border.right,
                                y: layout.location.y - resolved_border.top,
                            }
                        } else {
                            Point {
                                x: layout.location.x - resolved_border.left,
                                y: layout.location.y - resolved_border.top,
                            }
                        };
                        inflow_overflow_rect = inflow_overflow_rect.union(compute_scrollable_overflow_contribution(
                            contribution_location,
                            layout.size,
                            layout.scrollable_overflow_rect,
                            item.overflow,
                            item.contain,
                            is_scroll_container,
                        ));
                    }
                }
            }
        }
    }

    // Determine whether this node can be collapsed through
    let all_in_flow_children_can_be_collapsed_through = items.iter().all(|item| {
        #[cfg(feature = "float_layout")]
        if item.float.is_floated() {
            return true;
        }
        item.position.is_out_of_flow() || item.can_be_collapsed_through
    });
    // CSS2 §8.3.1: a box's top and bottom margins collapse through it only if its *used* height
    // is zero, so `height`/`min-height`/`max-height` are judged by the height they resolve to
    // (e.g. `height: 1px; max-height: 0` collapses, `min-height: 1%` under an auto-height
    // parent collapses) rather than by their computed values.
    let can_be_collapsed_through = !has_styles_preventing_being_collapsed_through
        && container_outer_height == 0.0
        && all_in_flow_children_can_be_collapsed_through;

    let mut output = LayoutOutput {
        size: final_outer_size,
        #[cfg(feature = "content_size")]
        scrollable_overflow_rect: Rect::ZERO,
        baselines: Baselines::from_first(first_baseline),
        // The margins of the children that leave the box: the parent collapses the box's own with them.
        // `Cache` does not keep the measured size of a box that has some.
        top_margin: if own_margins_collapse_with_children.start {
            first_child_top_margin_set
        } else {
            CollapsibleMarginSet::ZERO
        },
        bottom_margin: if own_bottom_margin_collapses_with_children {
            last_child_bottom_margin_set
        } else {
            CollapsibleMarginSet::ZERO
        },
        margins_can_collapse_through: can_be_collapsed_through,
        oof_candidates: OofCandidates::NONE,
        oof_positioning_area: None,
    };

    // Short-circuit if computing size.
    //
    // Note: it is important that we return the margin-collapsing related outputs here as Parent block containers
    // rely on the `top_margin`/`bottom_margin` of their children to compute their own intrinsic height.
    if run_mode == RunMode::ComputeSize {
        return output;
    }

    // Commit deferred child layouts to the tree.
    for item in items.iter() {
        if let Some(layout) = item.final_layout.as_ref() {
            tree.set_unrounded_layout(item.node_id, layout);
        }
    }

    // 4. Collect out-of-flow candidates in document order (direct out-of-flow children plus
    // candidates bubbled from in-flow children's subtrees). These are laid out by the
    // out-of-flow positioning pass (`compute_oof_layout`), which runs after this algorithm.
    let mut candidates = OofCandidates::new();
    for item in items.iter_mut() {
        if item.position.is_out_of_flow() {
            // The static-position rectangle of an out-of-flow child of a block container spans
            // the container's content box in the inline axis, and is a zero-height line at the
            // child's hypothetical position in the block axis. The child's self-alignment
            // properties determine how it is aligned within that rectangle.
            // <https://www.w3.org/TR/css-position-3/#staticpos-rect>
            let inline_area = Line {
                start: resolved_content_box_inset.left,
                end: container_outer_width - resolved_content_box_inset.right,
            };
            let block_area = Line { start: item.static_position.y, end: item.static_position.y };
            // A `justify_self` of `None` takes the container's `justify-items`. Block containers have
            // no `align-items`, so an `align_self` of `None` behaves as `normal`.
            let justify_self =
                item.justify_self.unwrap_or(justify_items).resolve_self_relative(item.direction, direction, true);
            let align_self =
                item.align_self.unwrap_or(AlignItems::NORMAL).resolve_self_relative(item.direction, direction, false);
            candidates.push(OofCandidate {
                node: item.node_id,
                order: item.order,
                position: item.position,
                static_position: Point {
                    x: AxisStaticPosition::from_alignment(justify_self, inline_area, direction.is_rtl()),
                    y: AxisStaticPosition::from_alignment(align_self, block_area, false),
                },
            });
        } else if !item.oof_candidates.is_empty() {
            // Translate anchors from item-relative to container-relative coordinates
            if let Some(layout) = item.final_layout.as_ref() {
                item.oof_candidates.translate(layout.location);
            }
            candidates.append(&mut item.oof_candidates);
        }
    }

    let absolute_position_inset = resolved_border + scrollbar_gutter;
    let absolute_position_area = final_outer_size - absolute_position_inset.sum_axes();
    let absolute_position_offset = Point { x: absolute_position_inset.left, y: absolute_position_inset.top };
    output.oof_candidates = candidates;
    output.oof_positioning_area =
        Some(OofPositioningArea { size: absolute_position_area, offset: absolute_position_offset });

    #[cfg(feature = "content_size")]
    {
        // A scroll container's own padding at the end of the content is part of its scrollable
        // overflow region, so it is included in the in-flow overflow rect. Boxes that are not
        // scroll containers do not extend their overflow region by their own padding.
        if is_scroll_container {
            inflow_overflow_rect.right +=
                if direction.is_rtl() { resolved_padding.left } else { resolved_padding.right };
            inflow_overflow_rect.bottom += resolved_padding.bottom;
        }
        output.scrollable_overflow_rect = inflow_overflow_rect;
    }

    // 5. Perform hidden layout on hidden children
    let len = tree.child_count(node_id);
    for order in 0..len {
        let child = tree.get_child_id(node_id, order);
        let child_style = tree.get_block_child_style(child);
        if child_style.box_generation_mode() == BoxGenerationMode::None {
            drop(child_style);
            tree.set_unrounded_layout(child, &Layout::with_order(order as u32));
            tree.perform_child_layout(
                child,
                Size::NONE,
                Size::NONE,
                Size::MAX_CONTENT,
                SizingMode::InherentSize,
                Line::FALSE,
            );
        }
    }

    output
}

/// Whether the size of a child depends on the width of the container
fn has_width_percentages(style: &impl BlockItemStyle) -> bool {
    let (padding, border) = (style.padding(), style.border());
    let edges = [padding.left, padding.right, padding.top, padding.bottom].into_iter().chain([
        border.left,
        border.right,
        border.top,
        border.bottom,
    ]);
    style.size().width.into_raw().uses_percentage()
        || style.min_size().width.into_raw().uses_percentage()
        || style.max_size().width.into_raw().uses_percentage()
        || edges.into_iter().any(|edge| edge.into_raw().uses_percentage())
}

/// The size of a block laid out where `known` of it is known: a definite size in one axis transfers
/// through `aspect-ratio` to make the other definite (css-sizing-4). Deriving it from what is known
/// self-gates the transfer: a block parent fills an axis only when it's a real constraint (e.g. the
/// stretched width at final layout) and leaves it None while probing intrinsic sizes, so measure
/// passes stay content-based. Only a newly-filled axis is adopted (and clamped); an incoming known
/// size is left as the parent resolved it (re-clamping would undo padding/border overrides).
fn known_with_ratio(
    known: Size<Option<f32>>,
    aspect_ratio: Option<f32>,
    min_size: Size<Option<f32>>,
    max_size: Size<Option<f32>>,
) -> Size<Option<f32>> {
    let derived = known.maybe_apply_aspect_ratio(aspect_ratio).maybe_clamp(min_size, max_size);
    Size { width: known.width.or(derived.width), height: known.height.or(derived.height) }
}

/// The height that the percentages of the children of a block resolve against, its padding and border
/// included: the definite height it is laid out with, else the one its style asks for. Under
/// `SizingMode::ContentSize` the container's own `height`/`min-height` are ignored, so they cannot
/// serve as the percentage basis for children either
/// (https://drafts.csswg.org/css-flexbox/#min-size-auto: the content size suggestion must not be
/// influenced by the item's specified height).
fn children_percentage_height(
    known_height: Option<f32>,
    height: Option<f32>,
    min_height: Option<f32>,
    sizing_mode: SizingMode,
) -> Option<f32> {
    known_height.or(if sizing_mode == SizingMode::InherentSize { height.maybe_max(min_height) } else { None })
}

/// Whether a block of `style` lays out its content in a block formatting context of its own
fn establishes_new_bfc(style: &impl BlockContainerStyle) -> bool {
    let overflow = style.overflow();
    overflow.x.is_scroll_container()
        || overflow.y.is_scroll_container()
        || style.align_content().keyword != AlignContentKeyword::Normal
        || style.contain().establishes_independent_formatting_context()
}

/// Whether margins never collapse through block `node` of `style`, whatever its height, where it is not
/// the root of its block formatting context: also where an `aspect-ratio` makes its height of its width
/// (`nsBlockFrame::IsSelfEmpty`)
fn prevents_collapsing_through(
    tree: &impl LayoutBlockContainer,
    node: NodeId,
    style: &impl BlockContainerStyle,
    padding: Rect<f32>,
    border: Rect<f32>,
) -> bool {
    !style.is_block()
        || establishes_new_bfc(style)
        || style.position().is_out_of_flow()
        || padding.top > 0.0
        || padding.bottom > 0.0
        || border.top > 0.0
        || border.bottom > 0.0
        || style.aspect_ratio().is_some() && style.size().height.is_auto()
        || !tree.margins_may_collapse_through(node)
}

/// Whether an item is a block in the block formatting context of its container
fn is_in_parents_bfc(style: &impl BlockItemStyle) -> bool {
    let overflow = style.overflow();
    #[cfg(feature = "float_layout")]
    let is_floated = style.float() != Float::None;
    #[cfg(not(feature = "float_layout"))]
    let is_floated = false;
    style.is_block()
        && !style.is_table()
        && !style.position().is_out_of_flow()
        && !is_floated
        && !(overflow.x.is_scroll_container() || overflow.y.is_scroll_container())
        && !style.contain().establishes_independent_formatting_context()
        && style.align_content().keyword == AlignContentKeyword::Normal
}

/// Create a `Vec` of `BlockItem` structs where each item in the `Vec` represents a child of the current node,
/// and whether the size of one waits for the width of the node
#[inline]
fn generate_item_list(
    tree: &impl LayoutBlockContainer,
    node: NodeId,
    node_inner_size: Size<Option<f32>>,
) -> (Vec<BlockItem>, bool) {
    let mut waits_for_width = false;
    let items = tree
        .child_ids(node)
        .map(|child_node_id| (child_node_id, tree.get_block_child_style(child_node_id)))
        .filter(|(_, style)| style.box_generation_mode() != BoxGenerationMode::None)
        .enumerate()
        .map(|(order, (child_node_id, child_style))| {
            waits_for_width |= node_inner_size.width.is_none() && has_width_percentages(&child_style);
            generate_item(tree, child_node_id, &child_style, order as u32, node_inner_size)
        })
        .collect();
    (items, waits_for_width)
}

/// Create the `BlockItem` of a child of a block with the passed size
#[inline]
fn generate_item<'a, Tree: LayoutBlockContainer + 'a>(
    tree: &Tree,
    child_node_id: NodeId,
    child_style: &Tree::BlockItemStyle<'a>,
    order: u32,
    node_inner_size: Size<Option<f32>>,
) -> BlockItem {
    let aspect_ratio = child_style.aspect_ratio();
    let padding = child_style.padding().resolve_or_zero(node_inner_size.width, |val, basis| tree.calc(val, basis));
    let border = child_style.border().resolve_or_zero(node_inner_size.width, |val, basis| tree.calc(val, basis));
    let pb_sum = (padding + border).sum_axes();
    let box_sizing_adjustment = if child_style.box_sizing() == BoxSizing::ContentBox { pb_sum } else { Size::ZERO };

    let position = child_style.position();
    let overflow = child_style.overflow();

    #[cfg(feature = "float_layout")]
    let float = child_style.float();
    let is_table = child_style.is_table();
    let is_compressible_replaced = child_style.is_compressible_replaced();
    let contain = child_style.contain();

    let is_in_same_bfc = is_in_parents_bfc(child_style);

    BlockItem {
        node_id: child_node_id,
        order,
        is_table,
        is_compressible_replaced,
        is_in_same_bfc,
        #[cfg(feature = "float_layout")]
        float,
        #[cfg(feature = "float_layout")]
        clear: child_style.clear(),
        size_style: child_style.size(),
        size: child_style
            .size()
            .maybe_resolve(node_inner_size, |val, basis| tree.calc(val, basis))
            .maybe_apply_aspect_ratio(aspect_ratio)
            .maybe_add(box_sizing_adjustment),
        min_size: child_style
            .min_size()
            .maybe_resolve(node_inner_size, |val, basis| tree.calc(val, basis))
            .maybe_apply_aspect_ratio(aspect_ratio)
            .maybe_add(box_sizing_adjustment),
        max_size: child_style
            .max_size()
            .maybe_resolve(node_inner_size, |val, basis| tree.calc(val, basis))
            .maybe_apply_aspect_ratio(aspect_ratio)
            .maybe_add(box_sizing_adjustment),
        overflow,
        contain,
        scrollbar_width: child_style.scrollbar_width(),
        position,
        direction: child_style.direction(),
        align_self: child_style.align_self(),
        justify_self: child_style.justify_self(),
        inset: child_style.inset(),
        margin: child_style.margin(),
        padding,
        border,
        padding_border_sum: pb_sum,

        // Fields to be computed later (for now we initialise with dummy values)
        computed_size: Size::zero(),
        static_position: Point::zero(),
        can_be_collapsed_through: false,
        final_layout: None,
        oof_candidates: OofCandidates::new(),
    }
}

/// Resolve the `stretch` sizing keyword for an item's height style. In the block axis the
/// intrinsic sizing keywords (`min-content`, `max-content`, `fit-content`, `fit-content(...)`)
/// are all equal to the content size, which is what an auto height already resolves to, so
/// only `stretch` requires explicit resolution.
///
/// Each of the item's block-axis margins is subtracted from the stretch size unless it is
/// flagged in `margins_treated_as_zero`: when stretching a block-level box, a margin that
/// could collapse through the corresponding edge of the containing block (which has neither
/// border nor padding on that side and does not establish a new BFC) is treated as zero.
/// <https://github.com/w3c/csswg-drafts/issues/11044#issuecomment-2599101601>
/// <https://github.com/w3c/csswg-drafts/issues/13260>
#[inline]
fn resolve_stretch_height(
    height_style: Dimension,
    container_inner_height: Option<f32>,
    item_margin: Rect<f32>,
    margins_treated_as_zero: Line<bool>,
) -> Option<f32> {
    if !height_style.is_stretch() {
        return None;
    }
    let mut height = container_inner_height?;
    if !margins_treated_as_zero.start {
        height -= item_margin.top;
    }
    if !margins_treated_as_zero.end {
        height -= item_margin.bottom;
    }
    Some(height)
}

/// Compute the offset applied to a box by its `inset` if it is `position: relative` (CSS2.2 9.4.3).
///
/// Percentages resolve against the containing block's content box (`parent_size`); a percentage
/// that cannot be resolved behaves as `auto`. If both insets in an axis are non-auto, `top` wins
/// over `bottom`, and `left` wins over `right` in LTR (`right` over `left` in RTL).
#[inline]
fn resolve_relative_offset(
    item: &BlockItem,
    parent_size: Size<Option<f32>>,
    direction: Direction,
    tree: &impl LayoutPartialTree,
) -> Point<f32> {
    if item.position != Position::Relative {
        return Point::ZERO;
    }
    let inset = item.inset.zip_size(parent_size, |p, s| p.maybe_resolve(s, |val, basis| tree.calc(val, basis)));
    let x = if direction.is_rtl() {
        inset.right.map(|x| -x).or(inset.left)
    } else {
        inset.left.or(inset.right.map(|x| -x))
    };
    Point { x: x.unwrap_or(0.0), y: inset.top.or(inset.bottom.map(|x| -x)).unwrap_or(0.0) }
}

/// Compute the content-based width in the case that the width of the container is not known
#[inline]
fn determine_content_based_container_width(
    tree: &mut impl LayoutPartialTree,
    items: &[BlockItem],
    available_width: AvailableSpace,
) -> f32 {
    let available_space = Size { width: available_width, height: AvailableSpace::MinContent };

    #[cfg(not(feature = "float_layout"))]
    let mut max_child_width = 0.0;
    #[cfg(feature = "float_layout")]
    let mut float_contribution = FloatIntrinsicWidthCalculator::new(available_width);
    for item in items.iter().filter(|item| !item.position.is_out_of_flow()) {
        // A table is as wide as its columns need, whatever its width
        let known_dimensions =
            if item.is_table { Size::NONE } else { item.size.maybe_clamp(item.min_size, item.max_size) };

        let item_x_margin_sum =
            item.margin.resolve_or_zero(Some(0.0), |val, basis| tree.calc(val, basis)).horizontal_axis_sum();
        let width = known_dimensions.width.unwrap_or_else(|| {
            let item_available_width =
                match resolve_sizing_keyword(item.size_style.width, None, None, |val, basis| tree.calc(val, basis)) {
                    Some(SizingKeywordResolution::Measure(available_width)) => available_width,
                    Some(SizingKeywordResolution::Exact(width)) => AvailableSpace::Definite(width),
                    None => available_space.width.maybe_sub(item_x_margin_sum),
                };
            tree.measure_child_size(
                item.node_id,
                known_dimensions,
                Size::NONE,
                Size { width: item_available_width, height: available_space.height },
                SizingMode::InherentSize,
                crate::AbsoluteAxis::Horizontal,
                // Must match the value passed when laying the item out (see `Cache`)
                if item.is_in_same_bfc { Line::TRUE } else { Line::FALSE },
            )
        });

        let width = f32_max(width, item.padding_border_sum.width) + item_x_margin_sum;

        #[cfg(feature = "float_layout")]
        if let Some(direction) = item.float.float_direction() {
            float_contribution.add_float(width, direction, item.clear);
            continue;
        }

        #[cfg(feature = "float_layout")]
        if item.is_in_same_bfc {
            float_contribution.add_block(width);
        } else {
            float_contribution.add_float_avoiding_box(width, item.clear);
        }
        #[cfg(not(feature = "float_layout"))]
        {
            max_child_width = f32_max(max_child_width, width);
        }
    }

    #[cfg(feature = "float_layout")]
    let max_child_width = float_contribution.result();

    max_child_width
}

/// What the size of an in-flow item resolves against
struct ItemContainer {
    /// The size that the percentages of the item resolve against
    inner_size: Size<Option<f32>>,
    /// The width of the container's content box
    inner_width: f32,
    /// The margins of the items which are not a part of a `stretch` height
    margins_treated_as_zero: Line<bool>,
    /// Whether the `justify-self` of the item is `stretch`
    is_stretch: bool,
    /// Whether the `justify-self` of the item is neither `normal` nor `stretch`
    is_aligned: bool,
}

impl ItemContainer {
    /// The width of an item that fills the container, whatever the floats leave of it
    fn stretch_width(&self, item_margin: Rect<f32>) -> f32 {
        self.stretch_width_in([0.0, 0.0], item_margin)
    }

    /// The width of an item that fills what `insets` leave of the container
    fn stretch_width_in(&self, insets: [f32; 2], item_margin: Rect<f32>) -> f32 {
        (self.inner_width - insets[0] - insets[1] - item_margin.horizontal_axis_sum()).max(0.0)
    }
}

/// The space an in-flow item is laid out in
#[derive(Clone, Copy)]
struct FloatAvoidingSpace {
    /// The position of the item's top
    y: f32,
    /// How much narrower the space is than the container's content box, on the left and on the right
    insets: [f32; 2],
}

/// The width an item that sizes itself has for that where its margin box can be as wide as
/// `stretch_width` without its margins
fn item_available_width(
    item: &BlockItem,
    stretch_width: f32,
    item_margin: Rect<f32>,
    container: &ItemContainer,
) -> AvailableSpace {
    // The sizing keywords are about the container, whatever the floats leave of it
    AvailableSpace::Definite(if item.size_style.width.is_sizing_keyword() {
        container.stretch_width(item_margin)
    } else {
        stretch_width
    })
}

/// The known dimensions an item is laid out with where its margin box can be as wide as
/// `stretch_width` without its margins
fn resolve_item_known_dimensions(
    tree: &mut impl LayoutBlockContainer,
    item: &BlockItem,
    stretch_width: f32,
    item_margin: Rect<f32>,
    container: &ItemContainer,
) -> Size<Option<f32>> {
    // Unless stretched, tables and compressible replaced elements resolve their own width
    // <https://www.w3.org/TR/CSS22/visudet.html#block-replaced-width>
    if (item.is_table || item.is_compressible_replaced) && !container.is_stretch {
        return Size::NONE;
    }

    // The automatic width of a block-level box whose `justify-self` is neither `normal` nor `stretch`
    // is equivalent to `fit-content` rather than `stretch`
    let (width_style, keyword_stretch_width) = if container.is_aligned && item.size_style.width.is_auto() {
        (Dimension::fit_content(), stretch_width)
    } else {
        // The sizing keywords are about the container, whatever the floats leave of it
        (item.size_style.width, container.stretch_width(item_margin))
    };

    // Items with a sizing keyword width (min-content, max-content, fit-content,
    // fit-content(...), stretch) resolve their width either directly or by measuring
    // the item under the corresponding available space constraint
    let keyword_width =
        resolve_sizing_keyword(width_style, Some(keyword_stretch_width), Some(container.inner_width), |val, basis| {
            tree.calc(val, basis)
        })
        .map(|resolution| match resolution {
            SizingKeywordResolution::Exact(width) => width,
            SizingKeywordResolution::Measure(available_width) => {
                measure_item_width(tree, item, available_width, container.inner_size)
            }
        });

    Size {
        width: Some(
            item.size
                .width
                .or(keyword_width)
                .unwrap_or(stretch_width)
                .maybe_clamp(item.min_size.width, item.max_size.width)
                .maybe_clamp(item.min_size.width, item.max_size.width),
        ),
        height: resolve_item_known_height(item, item_margin, container),
    }
}

/// The height an in-flow item is laid out with, if it is known before
fn resolve_item_known_height(item: &BlockItem, item_margin: Rect<f32>, container: &ItemContainer) -> Option<f32> {
    let keyword_height = resolve_stretch_height(
        item.size_style.height,
        container.inner_size.height,
        item_margin,
        container.margins_treated_as_zero,
    );
    item.size.height.or(keyword_height).maybe_clamp(item.min_size.height, item.max_size.height)
}

/// Measure the width of an in-flow item in the passed available width
fn measure_item_width(
    tree: &mut impl LayoutBlockContainer,
    item: &BlockItem,
    available_width: AvailableSpace,
    container_inner_size: Size<Option<f32>>,
) -> f32 {
    tree.measure_child_size(
        item.node_id,
        Size::NONE,
        container_inner_size,
        Size { width: available_width, height: AvailableSpace::MaxContent },
        SizingMode::InherentSize,
        crate::AbsoluteAxis::Horizontal,
        // Must match the value passed when laying the item out (see `Cache`)
        if item.is_in_same_bfc { Line::TRUE } else { Line::FALSE },
    )
}

#[cfg(feature = "float_layout")]
impl FloatBand {
    /// How much narrower than the container the space is that a box with `item_margin` gets beside
    /// the floats, which its margins may overlap (`BlockReflowState::ComputeFloatAvoidingOffsets`)
    fn float_avoiding_insets(&self, item_margin: Rect<f32>) -> [f32; 2] {
        if !self.has_floats() {
            return [0.0, 0.0];
        }
        [(self.insets[0] - item_margin.left).max(0.0), (self.insets[1] - item_margin.right).max(0.0)]
    }
}

/// Whether the border box of an item that avoids floats fits beside those of the band
/// (`BlockReflowState::FloatAvoidingBlockFitsInAvailSpace`): what its end margin takes does not count.
/// The item is `least_width` wide at least, as a layout of it has shown
#[cfg(feature = "float_layout")]
fn item_fits_beside_floats(
    tree: &mut impl LayoutBlockContainer,
    item: &BlockItem,
    band: &FloatBand,
    item_margin: Rect<f32>,
    least_width: f32,
    container: &ItemContainer,
    direction: Direction,
) -> bool {
    if !band.has_floats() {
        return true;
    }
    let insets = band.float_avoiding_insets(item_margin);
    let margin_sum = item_margin.horizontal_axis_sum();
    let stretch_width = container.stretch_width_in(insets, item_margin);
    let width = resolve_item_known_dimensions(tree, item, stretch_width, item_margin, container)
        .width
        .unwrap_or_else(|| {
            let available_width = item_available_width(item, stretch_width, item_margin, container);
            measure_item_width(tree, item, available_width, container.inner_size)
        })
        .max(item.padding_border_sum.width)
        .max(least_width);
    // Negative margins are at least as wide as an automatic width makes the box
    let fills = item.size_style.width.is_auto() || item.size_style.width.is_stretch();
    let width = if fills { width.max(-margin_sum) } else { width };
    let (start, end, start_margin) = match direction {
        Direction::Ltr => (band.insets[0], band.insets[1], item_margin.left),
        Direction::Rtl => (band.insets[1], band.insets[0], item_margin.right),
    };
    start.max(start_margin) + width + end <= container.inner_width + FIT_TOLERANCE
}

/// The first space at or below `y` that an item that avoids floats fits in by the floats beside its
/// top, and these floats (`BlockReflowState::ClearFloats`)
#[cfg(feature = "float_layout")]
#[allow(clippy::too_many_arguments)]
fn find_float_avoiding_space(
    tree: &mut impl LayoutBlockContainer,
    item: &BlockItem,
    mut y: f32,
    item_margin: Rect<f32>,
    least_width: f32,
    container: &ItemContainer,
    block_ctx: &BlockContext<'_>,
    direction: Direction,
) -> (FloatAvoidingSpace, FloatBand) {
    loop {
        let band = block_ctx.float_band(y, None);
        if item_fits_beside_floats(tree, item, &band, item_margin, least_width, container, direction) {
            return (FloatAvoidingSpace { y, insets: band.float_avoiding_insets(item_margin) }, band);
        }
        y = band.bottom;
    }
}

/// The margins that collapse at the top of an item
#[cfg(feature = "float_layout")]
struct LeadingMargins {
    /// The margins of the item and of the first blocks in it
    margins: CollapsibleMarginSet,
    /// Whether one of these blocks may turn out to have clearance, which its margin does not
    /// collapse through
    may_have_clearance: bool,
}

/// What the children of a block are laid out in
#[derive(Clone, Copy)]
struct ChildBox {
    /// The size that their percentages resolve against
    inner_size: Size<Option<f32>>,
    /// The margins that are not a part of a `stretch` height
    margins_adjoin: Line<bool>,
    /// The `justify-items` of the block
    justify_items: AlignItems,
    /// The `direction` of the block
    direction: Direction,
}

impl ChildBox {
    /// What `item` is laid out in, and its `justify-self`
    fn container_for(&self, item: &BlockItem) -> (ItemContainer, AlignSelf) {
        // `justify-self` on an in-flow block-level box (css-align-3 §6.1.1). `None` takes the
        // container's `justify-items`, and `normal` lays the box out according to the default
        // block layout rules. `stretch` does too: the default rules already stretch an
        // auto-width box, so it only differs from `normal` for tables and replaced boxes, which
        // would otherwise resolve their own width.
        let justify_self =
            item.justify_self.unwrap_or(self.justify_items).resolve_self_relative(item.direction, self.direction, true);
        let container = ItemContainer {
            inner_size: self.inner_size,
            inner_width: self.inner_size.width.unwrap_or(0.0),
            margins_treated_as_zero: self.margins_adjoin,
            is_stretch: justify_self.keyword == AlignItemsKeyword::Stretch,
            is_aligned: !matches!(justify_self.keyword, AlignItemsKeyword::Normal | AlignItemsKeyword::Stretch),
        };
        (container, justify_self)
    }
}

/// A block whose first blocks [`collapse_leading_margins`] looks at
#[cfg(feature = "float_layout")]
struct LeadingBlock {
    /// The item of the block in its parent
    item: BlockItem,
    /// The next child to look at
    next: usize,
    /// What its children are laid out in, once one of them needed it
    children: Option<ChildBox>,
    /// Whether the margins collapse through the block if they do through its children
    is_flat: bool,
    /// The bottom margin of the block
    bottom_margin: f32,
}

/// Whether what `style` resolves depends on the size of the box it is in
#[cfg(feature = "float_layout")]
fn depends_on_container(style: &impl BlockItemStyle) -> bool {
    let (margin, padding, border) = (style.margin(), style.padding(), style.border());
    let (size, min_size, max_size) = (style.size(), style.min_size(), style.max_size());
    let values = [
        margin.left.into_raw(),
        margin.right.into_raw(),
        margin.top.into_raw(),
        margin.bottom.into_raw(),
        padding.left.into_raw(),
        padding.right.into_raw(),
        padding.top.into_raw(),
        padding.bottom.into_raw(),
        border.left.into_raw(),
        border.right.into_raw(),
        border.top.into_raw(),
        border.bottom.into_raw(),
        size.width.into_raw(),
        size.height.into_raw(),
        min_size.width.into_raw(),
        min_size.height.into_raw(),
        max_size.width.into_raw(),
        max_size.height.into_raw(),
    ];
    style.aspect_ratio().is_some() || size.height.is_stretch() || values.iter().any(|value| value.uses_percentage())
}

/// What the children of `blocks`' last are laid out in, each block being the child of the one before
/// it and the first one of a block whose children `root` is about
#[cfg(feature = "float_layout")]
fn leading_child_box(tree: &mut impl LayoutBlockContainer, blocks: &mut [LeadingBlock], root: &ChildBox) -> ChildBox {
    let known = blocks.iter().rposition(|block| block.children.is_some());
    let mut parent = known.and_then(|known| blocks[known].children).unwrap_or(*root);
    for block in &mut blocks[known.map_or(0, |known| known + 1)..] {
        let item = &block.item;
        let (container, _) = parent.container_for(item);
        let margin = item.margin.resolve_or_zero(Some(container.inner_width), |val, basis| tree.calc(val, basis));
        // As the layout of the block measures it
        let stretch_width = container.stretch_width(margin);
        let known_dimensions = resolve_item_known_dimensions(tree, item, stretch_width, margin, &container);
        let width = tree.measure_child_size(
            item.node_id,
            known_dimensions,
            container.inner_size,
            Size {
                width: item_available_width(item, stretch_width, margin, &container),
                height: AvailableSpace::MaxContent,
            },
            SizingMode::InherentSize,
            crate::AbsoluteAxis::Horizontal,
            Line::TRUE,
        );
        let style = tree.get_block_container_style(item.node_id);
        let known = known_with_ratio(
            Size { width: Some(width), height: known_dimensions.height },
            style.aspect_ratio(),
            item.min_size,
            item.max_size,
        );
        let height =
            children_percentage_height(known.height, item.size.height, item.min_size.height, SizingMode::InherentSize);
        parent = ChildBox {
            inner_size: Size {
                width: Some((width - item.padding_border_sum.width).max(0.0)),
                height: height.maybe_sub(item.padding_border_sum.height),
            },
            margins_adjoin: Line { start: true, end: item.padding.bottom == 0.0 && item.border.bottom == 0.0 },
            justify_items: style.justify_items(),
            direction: style.direction(),
        };
        block.children = Some(parent);
    }
    parent
}

/// The block `node`, an item that `parent` is about, if its first blocks collapse their margins with
/// its own
#[cfg(feature = "float_layout")]
fn leading_block(
    tree: &mut impl LayoutBlockContainer,
    node: NodeId,
    parent: &ChildBox,
    margin: Rect<f32>,
) -> Option<LeadingBlock> {
    let style = tree.get_block_child_style(node);
    let item = generate_item(tree, node, &style, 0, parent.inner_size);
    drop(style);
    if item.padding.top != 0.0 || item.border.top != 0.0 {
        return None;
    }
    let (container, _) = parent.container_for(&item);
    let style = tree.get_block_container_style(node);
    let prevents = prevents_collapsing_through(tree, node, &style, item.padding, item.border);
    drop(style);
    // The height it has without content. A walk of its children only gets that far if it has no
    // `aspect-ratio`, which would turn its width into a height.
    let height = resolve_item_known_height(&item, margin, &container)
        .unwrap_or_else(|| 0.0.maybe_clamp(item.min_size.height, item.max_size.height));
    let is_flat = !prevents && height == 0.0;
    Some(LeadingBlock { item, next: 0, children: None, is_flat, bottom_margin: margin.bottom })
}

/// Collapse `margins`, which those of `item` are in, with the margins of the first blocks in it before
/// they are laid out (`nsBlockReflowContext::ComputeCollapsedBStartMargin`), down to that of the block
/// that has clearance. Its blocks resolve their sizes as their layout does. The margins collapse through a
/// block that is not a container of blocks where the tree says it has no content
/// ([`LayoutBlockContainer::has_no_content`]) and its height lets them.
#[cfg(feature = "float_layout")]
fn collapse_leading_margins(
    tree: &mut impl LayoutBlockContainer,
    item: NodeId,
    parent: &ChildBox,
    item_margin: Rect<f32>,
    margins: CollapsibleMarginSet,
    clearance: Option<NodeId>,
) -> LeadingMargins {
    let mut leading = LeadingMargins { margins, may_have_clearance: false };
    // What is in a block that is not walked may have clearance
    if !tree.has_block_children(item) {
        leading.may_have_clearance = true;
        return leading;
    }
    // Its own bottom margin is not one of those at its top
    let Some(block) = leading_block(tree, item, parent, Rect { bottom: 0.0, ..item_margin }) else {
        return leading;
    };
    let mut blocks = vec![block];
    while let Some(block) = blocks.last_mut() {
        let node = block.item.node_id;
        if block.next == tree.child_count(node) {
            if !block.is_flat {
                break;
            }
            leading.margins = leading.margins.collapse_with_margin(block.bottom_margin);
            blocks.pop();
            continue;
        }
        let child = tree.get_child_id(node, block.next);
        block.next += 1;
        if Some(child) == clearance {
            break;
        }
        let style = tree.get_block_child_style(child);
        if style.box_generation_mode() == BoxGenerationMode::None
            || style.position().is_out_of_flow()
            || style.float() != Float::None
        {
            continue;
        }
        let is_in_same_bfc = is_in_parents_bfc(&style);
        leading.may_have_clearance |= !is_in_same_bfc || style.clear() != Clear::None;
        let needs_container = depends_on_container(&style);
        let raw_margin = style.margin();
        // Nothing in its style gives it a height, so that it is flat if nothing prevents it
        let (padding, border) = (style.padding(), style.border());
        let is_plain = style.size().height.is_auto()
            && (style.min_size().height.is_auto() || style.min_size().height.into_raw().is_zero())
            && [padding.top, padding.bottom, border.top, border.bottom].iter().all(|edge| edge.into_raw().is_zero());
        drop(style);
        let children = if needs_container {
            leading_child_box(tree, &mut blocks, parent)
        } else {
            ChildBox { inner_size: Size::NONE, ..*parent }
        };
        let margin = raw_margin.resolve_or_zero(children.inner_size.width, |val, basis| tree.calc(val, basis));
        leading.margins = leading.margins.collapse_with_margin(margin.top);
        if !is_in_same_bfc {
            break;
        }
        if !tree.has_block_children(child) {
            let is_empty = tree.has_no_content(child)
                && if is_plain {
                    let style = tree.get_block_container_style(child);
                    !prevents_collapsing_through(tree, child, &style, Rect::ZERO, Rect::ZERO)
                } else {
                    leading_block(tree, child, &children, margin).is_some_and(|block| block.is_flat)
                };
            if !is_empty {
                break;
            }
            leading.margins = leading.margins.collapse_with_margin(margin.bottom);
            continue;
        }
        match leading_block(tree, child, &children, margin) {
            Some(block) => blocks.push(block),
            None => break,
        }
    }
    leading
}

/// Compute each child's final size and position
#[inline]
#[allow(clippy::too_many_arguments)]
fn perform_final_layout_on_in_flow_children<Tree: LayoutBlockContainer>(
    tree: &mut Tree,
    run_mode: RunMode,
    items: &mut [BlockItem],
    container_outer_width: f32,
    container_percentage_resolution_height: Option<f32>,
    content_box_inset: Rect<f32>,
    resolved_content_box_inset: Rect<f32>,
    resolved_border: Rect<f32>,
    text_align: TextAlign,
    justify_items: AlignItems,
    direction: Direction,
    own_margins_collapse_with_children: Line<bool>,
    children_margins_adjoin_own_edges: Line<bool>,
    only_top_margin: bool,
    #[cfg(feature = "content_size")] is_scroll_container: bool,
    block_ctx: &mut BlockContext<'_>,
) -> (Rect<f32>, f32, CollapsibleMarginSet, CollapsibleMarginSet, Option<f32>) {
    // Resolve container_inner_width for sizing child nodes using initial content_box_inset
    let container_inner_width = (container_outer_width - resolved_content_box_inset.horizontal_axis_sum()).max(0.0);
    let container_percentage_resolution_height =
        container_percentage_resolution_height.maybe_sub(resolved_content_box_inset.vertical_axis_sum());
    let parent_size = Size { width: Some(container_inner_width), height: container_percentage_resolution_height };
    // Vertical available space in block flow is indefinite, NOT a min-content
    // constraint: MaxContent is taffy's representation of "indefinite".
    // Passing MinContent here made every descendant grid believe it was being
    // sized under a min-content constraint, in which the maximize-tracks step
    // has zero free space — so auto rows containing only scroll-container
    // items (overflow != visible, automatic minimum size = 0) collapsed to
    // zero height. Browsers size such rows to the item's content.
    let available_space =
        Size { width: AvailableSpace::Definite(container_inner_width), height: AvailableSpace::MaxContent };

    // TODO: handle nested blocks with different widths
    #[cfg(feature = "float_layout")]
    if block_ctx.is_bfc_root() {
        block_ctx.set_width(container_outer_width);
        block_ctx.apply_content_box_inset([resolved_content_box_inset.left, resolved_content_box_inset.right]);
    }

    #[cfg_attr(not(feature = "content_size"), allow(unused_mut))]
    let mut inflow_overflow_rect = Rect::ZERO;
    let mut committed_y_offset = resolved_content_box_inset.top;
    let mut y_offset_for_absolute = resolved_content_box_inset.top;
    let mut first_child_top_margin_set = CollapsibleMarginSet::ZERO;
    let mut active_collapsible_margin_set = CollapsibleMarginSet::ZERO;
    let mut is_collapsing_with_first_margin_set = true;
    let mut first_baseline: Option<f32> = None;
    // Whether the active margin set contains the margins of a self-collapsing element with
    // clearance. Such margins collapse with the margins of following siblings but the resulting
    // margin does not collapse with the bottom margin of the parent block.
    let mut active_margin_set_has_clearance = false;
    // The margins below the empty items whose top margins collapse with the top of the container: only
    // the bottom margins of the last of them, whose top margins the container's took out
    // (`nsBlockReflowContext::ReflowBlock` and `PlaceBlock`)
    let mut escaped_bottom_margin = CollapsibleMarginSet::ZERO;
    let child_box = ChildBox {
        inner_size: parent_size,
        margins_adjoin: children_margins_adjoin_own_edges,
        justify_items,
        direction,
    };

    #[cfg_attr(not(feature = "float_layout"), allow(unused_labels))]
    'items: for item in items.iter_mut() {
        // The margins from here on do not reach the top of the container
        if only_top_margin && !is_collapsing_with_first_margin_set {
            break;
        }
        if item.position.is_out_of_flow() {
            let x = match direction {
                Direction::Ltr => resolved_content_box_inset.left,
                Direction::Rtl => container_outer_width - resolved_content_box_inset.right,
            };
            item.static_position = Point { x, y: y_offset_for_absolute }
        } else {
            let item_margin = item
                .margin
                .map(|margin| margin.resolve_to_option(container_inner_width, |val, basis| tree.calc(val, basis)));
            let item_non_auto_margin = item_margin.map(|m| m.unwrap_or(0.0));
            let item_non_auto_x_margin_sum = item_non_auto_margin.horizontal_axis_sum();

            let scrollbar_size = Size {
                width: if item.overflow.y == Overflow::Scroll { item.scrollbar_width } else { 0.0 },
                height: if item.overflow.x == Overflow::Scroll { item.scrollbar_width } else { 0.0 },
            };

            // Handle floated boxes
            #[cfg(feature = "float_layout")]
            if let Some(float_direction) = item.float.float_direction() {
                // A float with `width: auto` is shrink-to-fit (fit-content) sized: the available
                // space clamped between its min-content and max-content sizes.
                let available_width = (container_inner_width - item_non_auto_x_margin_sum).max(0.0);
                let (item_known_width, item_available_width) = match resolve_sizing_keyword(
                    item.size_style.width,
                    Some(available_width),
                    Some(container_inner_width),
                    |val, basis| tree.calc(val, basis),
                ) {
                    Some(SizingKeywordResolution::Measure(available)) => (None, available),
                    Some(SizingKeywordResolution::Exact(width)) => (Some(width), AvailableSpace::Definite(width)),
                    None => (None, AvailableSpace::Definite(available_width)),
                };
                let item_known_height = resolve_stretch_height(
                    item.size_style.height,
                    container_percentage_resolution_height,
                    item_non_auto_margin,
                    // The margins of a float never collapse
                    Line::FALSE,
                );
                let mut item_layout = tree.perform_child_layout(
                    item.node_id,
                    Size { width: item_known_width, height: item_known_height },
                    parent_size,
                    Size { width: item_available_width, height: AvailableSpace::MaxContent },
                    SizingMode::InherentSize,
                    // A float establishes a new block formatting context: its margins do not
                    // collapse with the margins of its children
                    Line::FALSE,
                );
                item.oof_candidates = item_layout.oof_candidates.take();
                let margin_box = item_layout.size + item_non_auto_margin.sum_axes();

                // Floats that occur between collapsing margins are positioned as if they had an otherwise
                // empty anonymous block parent taking part in the flow, so the pending collapsible margins
                // contribute to the float's minimum y position (unless those margins collapse with the
                // container's own top margin, in which case they are applied outside the container).
                //
                let adjoins_top_margins =
                    is_collapsing_with_first_margin_set && own_margins_collapse_with_children.start;
                let y_offset_for_float = if adjoins_top_margins {
                    committed_y_offset
                } else {
                    committed_y_offset + active_collapsible_margin_set.resolve()
                };

                let mut location = block_ctx.place_floated_box(
                    item.node_id.into(),
                    margin_box,
                    y_offset_for_float,
                    float_direction,
                    item.clear,
                );

                // Ensure that content that appears after a float does not get positioned before/above the float
                //
                // FIXME: this isn't quite right, because a second float at the same location
                // shouldn't cause content to push down to it's level
                // committed_y_offset = committed_y_offset.max(location.y);
                // y_offset_for_absolute = y_offset_for_absolute.max(location.y);

                // Convert the margin-box location returned by float placement into a border-box location
                // for the output Layout
                location.y += item_non_auto_margin.top;
                location.x += item_non_auto_margin.left;

                // A relatively positioned float is placed as a float first, then offset by its
                // inset. The offset does not affect the placement of other content (CSS 2.2 9.4.3).
                let inset_offset = resolve_relative_offset(item, parent_size, direction, tree);
                location.x += inset_offset.x;
                location.y += inset_offset.y;

                // println!("BLOCK FLOATED BOX ({:?}) {:?}", item.node_id, float_direction);
                // println!("w:{} h:{} x:{}, y:{}", margin_box.width, margin_box.height, location.x, location.y);

                // Deferred to the post-loop pass in `compute_inner` (like in-flow items) so that
                // `align-content` can shift `location.y` before the layout is committed.
                item.final_layout = Some(Layout {
                    order: item.order,
                    size: item_layout.size,
                    #[cfg(feature = "content_size")]
                    scrollable_overflow_rect: item_layout.scrollable_overflow_rect,
                    scrollbar_size,
                    location,
                    padding: item.padding,
                    border: item.border,
                    margin: item_non_auto_margin,
                });

                #[cfg(feature = "content_size")]
                {
                    // TODO: Should the overflow of floated boxes count as "inflow_overflow_rect"
                    // or should it be counted separately?
                    let contribution_location = if direction.is_rtl() {
                        Point {
                            x: container_outer_width - (location.x + item_layout.size.width) - resolved_border.right,
                            y: location.y - resolved_border.top,
                        }
                    } else {
                        Point { x: location.x - resolved_border.left, y: location.y - resolved_border.top }
                    };
                    inflow_overflow_rect = inflow_overflow_rect.union(compute_scrollable_overflow_contribution(
                        contribution_location,
                        item_layout.size,
                        item_layout.scrollable_overflow_rect,
                        item.overflow,
                        item.contain,
                        is_scroll_container,
                    ));
                }

                continue;
            }

            // Handle non-floated boxes

            // Whether the margins of the item collapse with the top margin of the container, which then
            // takes them out of it
            let margins_escape = is_collapsing_with_first_margin_set && own_margins_collapse_with_children.start;

            let (container, justify_self) = child_box.container_for(item);
            // The (resolved) `justify-self` if it is neither `normal` nor `stretch`
            let non_stretch_justify_self = container.is_aligned.then_some(justify_self);

            // Where the item goes before its first blocks are laid out: the margins of these that collapse
            // with its own move it, and what is in it goes around the floats beside that place
            // (`nsBlockFrame::ReflowBlockFrame`)
            let top_margins = active_collapsible_margin_set.collapse_with_margin(item_non_auto_margin.top);
            #[cfg_attr(not(feature = "float_layout"), allow(unused_mut))]
            let mut space = FloatAvoidingSpace {
                y: committed_y_offset + if margins_escape { 0.0 } else { top_margins.resolve() },
                insets: [0.0, 0.0],
            };
            #[cfg(not(feature = "float_layout"))]
            let has_clearance = false;
            // Whether the item has clearance, or moved down to avoid floats: its top margin then does not
            // collapse with those before it
            #[cfg(feature = "float_layout")]
            let mut has_clearance = margins_escape && block_ctx.top_clearance.is_of(item.node_id);
            #[cfg(feature = "float_layout")]
            let clear_threshold = block_ctx.cleared_threshold(item.clear);
            #[cfg(feature = "float_layout")]
            let mut may_retry = false;
            #[cfg(feature = "float_layout")]
            let is_beside_floats = clear_threshold.is_some()
                || block_ctx.has_active_floats(committed_y_offset)
                || tree.may_hold_floats(item.node_id);
            #[cfg(feature = "float_layout")]
            if item.is_in_same_bfc
                && (has_clearance || !margins_escape)
                && (is_beside_floats || block_ctx.has_active_floats(f32::NEG_INFINITY))
            {
                let leading =
                    collapse_leading_margins(tree, item.node_id, &child_box, item_non_auto_margin, top_margins, None);
                let y = committed_y_offset + leading.margins.resolve();
                // A negative margin may pull it up beside floats that end above
                if is_beside_floats || block_ctx.has_active_floats(y) {
                    may_retry = leading.may_have_clearance;
                    if !margins_escape {
                        space.y = y;
                    }
                }
            }
            #[cfg(feature = "float_layout")]
            let mut band = None;
            #[cfg(feature = "float_layout")]
            {
                let uncleared_y = space.y;
                let cleared_y = |y: f32| clear_threshold.map_or(y, |threshold| threshold.max(y));
                // The margins of the item collapse with those of the container, as far as known
                let is_in_top_margins = margins_escape && !has_clearance;
                if is_in_top_margins && block_ctx.top_clearance == TopClearance::Sought {
                    // Whether it has clearance is found below the bottom margins of the empty items before
                    // it, whose top margins the container's took out (`nsBlockFrame::ReflowBlockFrame`)
                    let y = uncleared_y + escaped_bottom_margin.resolve();
                    let has_clearance = if item.is_in_same_bfc {
                        cleared_y(y) > y
                    } else {
                        (cleared_y(y) > y || block_ctx.has_active_floats(y))
                            && find_float_avoiding_space(
                                tree,
                                item,
                                cleared_y(y),
                                item_non_auto_margin,
                                0.0,
                                &container,
                                block_ctx,
                                direction,
                            )
                            .0
                            .y > y
                    };
                    if has_clearance {
                        block_ctx.bfc.found_clearance = Some(item.node_id);
                        break 'items;
                    }
                }
                // Where the first of the items has clearance, the others do not turn out to
                if is_in_top_margins {
                    if !item.is_in_same_bfc && block_ctx.has_active_floats(uncleared_y) {
                        let beside = block_ctx.float_band(uncleared_y, None);
                        space.insets = beside.float_avoiding_insets(item_non_auto_margin);
                        band = Some(beside);
                    }
                } else if item.is_in_same_bfc {
                    space.y = cleared_y(uncleared_y);
                } else if cleared_y(uncleared_y) > uncleared_y || block_ctx.has_active_floats(uncleared_y) {
                    let (fitting_space, fitting_band) = find_float_avoiding_space(
                        tree,
                        item,
                        cleared_y(uncleared_y),
                        item_non_auto_margin,
                        0.0,
                        &container,
                        block_ctx,
                        direction,
                    );
                    space = fitting_space;
                    band = Some(fitting_band);
                }
                has_clearance |= space.y > uncleared_y;
            }

            let mut stretch_width = container.stretch_width_in(space.insets, item_non_auto_margin);
            let mut known_dimensions =
                resolve_item_known_dimensions(tree, item, stretch_width, item_non_auto_margin, &container);

            let inputs = LayoutInput {
                run_mode,
                sizing_mode: SizingMode::InherentSize,
                axis: RequestedAxis::Both,
                known_dimensions,
                known_dimensions_are_definite: Size { width: true, height: true },
                parent_size,
                available_space: available_space
                    .map_width(|_| item_available_width(item, stretch_width, item_non_auto_margin, &container)),
                vertical_margins_are_collapsible: if item.is_in_same_bfc { Line::TRUE } else { Line::FALSE },
            };

            // The height consumed by floats within a same-BFC child, relative to the child's
            // border-top. Added to the parent's contribution once the child's position is known.
            #[cfg(feature = "float_layout")]
            let mut child_float_contribution = f32::NEG_INFINITY;

            let mut item_layout = if item.is_in_same_bfc {
                // Replaced elements may not have a known width (they are sized by their
                // measure function rather than stretch-sized)
                let width = known_dimensions.width.unwrap_or(stretch_width).max(item.padding_border_sum.width);

                // The child's floats share the Block Formatting Context, so its insets are those of its
                // final position: auto margins, `direction` and legacy `text-align` count.
                let free_x_space = container_inner_width - item_non_auto_x_margin_sum - width;
                let alignment_offset = match (item_margin.left.is_none(), item_margin.right.is_none()) {
                    _ if free_x_space <= 0.0 || non_stretch_justify_self.is_some() => match direction {
                        Direction::Ltr => 0.0,
                        Direction::Rtl => free_x_space,
                    },
                    (true, true) => legacy_alignment_offset(TextAlign::LegacyCenter, direction, free_x_space),
                    (true, false) => free_x_space,
                    (false, true) => 0.0,
                    (false, false) => legacy_alignment_offset(text_align, direction, free_x_space),
                };
                let inset_left = item_non_auto_margin.left + content_box_inset.left + alignment_offset;
                let inset_right = container_outer_width - width - inset_left;
                let insets = [inset_left, inset_right];

                #[cfg(not(feature = "float_layout"))]
                let output = {
                    let mut child_block_ctx = block_ctx.sub_context(space.y, insets);
                    tree.compute_block_child_layout(item.node_id, inputs, Some(&mut child_block_ctx))
                };

                // Where a block at the top of the item turns out to have clearance, the margins down to it
                // only collapse with those of the item, which is laid out again. This other layout decides
                // of no clearance but that of the blocks whose margins do not collapse with these, so that
                // the search for clearance lays each block out at most twice however deep it is: the first
                // layout ends where it finds the clearance.
                #[cfg(feature = "float_layout")]
                let output = {
                    let mut top_clearance = match (may_retry, margins_escape && !has_clearance) {
                        (_, true) => block_ctx.top_clearance,
                        (true, false) => TopClearance::Sought,
                        (false, false) => TopClearance::Decided(None),
                    };
                    let floats_before = (may_retry && tree.may_hold_floats(item.node_id))
                        .then(|| block_ctx.bfc.float_context.snapshot());
                    let mut lay_out = |tree: &mut Tree, block_ctx: &mut BlockContext<'_>, y, top_clearance| {
                        let mut child_block_ctx = block_ctx.sub_context(y, insets);
                        child_block_ctx.top_clearance = top_clearance;
                        let output = tree.compute_block_child_layout(item.node_id, inputs, Some(&mut child_block_ctx));
                        child_float_contribution = child_block_ctx.floated_content_height_contribution();
                        output
                    };
                    let mut output = lay_out(tree, block_ctx, space.y, top_clearance);
                    if may_retry {
                        if let Some(found) = block_ctx.bfc.found_clearance.take() {
                            if let Some(floats) = floats_before {
                                block_ctx.bfc.float_context.restore(floats);
                            }
                            if has_clearance {
                                // Its own margin does not count for it anymore
                                let margin = if margins_escape { 0.0 } else { active_collapsible_margin_set.resolve() };
                                space.y = committed_y_offset + margin;
                                space.y = clear_threshold.map_or(space.y, |threshold| threshold.max(space.y));
                            } else {
                                let leading = collapse_leading_margins(
                                    tree,
                                    item.node_id,
                                    &child_box,
                                    item_non_auto_margin,
                                    top_margins,
                                    Some(found),
                                );
                                space.y = committed_y_offset + leading.margins.resolve();
                            }
                            top_clearance = TopClearance::Decided(Some(found));
                            output = lay_out(tree, block_ctx, space.y, top_clearance);
                        }
                    }
                    if block_ctx.is_cut_short() {
                        break 'items;
                    }
                    output
                };

                output
            } else {
                tree.compute_child_layout(item.node_id, inputs)
            };

            // The floats beside the whole of the box may leave less than those beside its top
            // (`nsBlockFrame::ReflowBlockFrame`)
            #[cfg(feature = "float_layout")]
            if let Some(mut band) = band {
                // What is between the top of the box and the place its margins begin at
                let mut top_margin = space.y - committed_y_offset;
                if has_clearance && !margins_escape {
                    top_margin -= top_margins.resolve();
                }
                let mut least_width = 0.0;
                loop {
                    let whole = block_ctx.float_band(space.y, Some(item_layout.size.height));
                    // Its content may have made it wider than its style says
                    let widened = known_dimensions.width.is_some_and(|width| item_layout.size.width > width)
                        && item_layout.size.width > least_width;
                    if !widened && whole.insets[0] <= band.insets[0] && whole.insets[1] <= band.insets[1] {
                        break;
                    }
                    if widened {
                        least_width = item_layout.size.width;
                    }
                    let margin = item_non_auto_margin;
                    let mut moved = false;
                    if item_fits_beside_floats(tree, item, &whole, margin, least_width, &container, direction) {
                        band.insets = whole.insets;
                        let insets = whole.float_avoiding_insets(margin);
                        if insets == space.insets {
                            break;
                        }
                        space.insets = insets;
                    } else {
                        // Gecko moves on from the place without the margin
                        (space, band) = find_float_avoiding_space(
                            tree,
                            item,
                            whole.bottom - top_margin,
                            margin,
                            least_width,
                            &container,
                            block_ctx,
                            direction,
                        );
                        top_margin = 0.0;
                        moved = true;
                    }
                    if margins_escape && !has_clearance && block_ctx.top_clearance == TopClearance::Sought {
                        block_ctx.bfc.found_clearance = Some(item.node_id);
                        break 'items;
                    }
                    has_clearance |= moved;
                    stretch_width = container.stretch_width_in(space.insets, item_non_auto_margin);
                    known_dimensions =
                        resolve_item_known_dimensions(tree, item, stretch_width, item_non_auto_margin, &container);
                    item_layout = tree.compute_child_layout(
                        item.node_id,
                        LayoutInput {
                            known_dimensions,
                            available_space: available_space.map_width(|_| {
                                item_available_width(item, stretch_width, item_non_auto_margin, &container)
                            }),
                            ..inputs
                        },
                    );
                }
            }
            item.oof_candidates = item_layout.oof_candidates.take();
            let final_size = item_layout.size;

            let top_margin_set = item_layout.top_margin.collapse_with_margin(item_margin.top.unwrap_or(0.0));
            let bottom_margin_set = item_layout.bottom_margin.collapse_with_margin(item_margin.bottom.unwrap_or(0.0));

            // Expand auto margins to fill available space
            // Note: Vertical auto-margins for relatively positioned block items simply resolve to 0.
            // See: https://www.w3.org/TR/CSS21/visudet.html#abs-non-replaced-width
            let free_x_space = f32_max(0.0, stretch_width - final_size.width);
            let (auto_margin_left, auto_margin_right) = if item_margin.left.is_none() && item_margin.right.is_none() {
                let left = centered_offset(free_x_space, direction.is_rtl());
                (left, free_x_space - left)
            } else {
                (free_x_space, free_x_space)
            };
            let mut resolved_margin = Rect {
                left: item_margin.left.unwrap_or(auto_margin_left),
                right: item_margin.right.unwrap_or(auto_margin_right),
                top: item_margin.top.unwrap_or(0.0),
                bottom: item_margin.bottom.unwrap_or(0.0),
            };

            // Resolve item inset
            let inset_offset = resolve_relative_offset(item, parent_size, direction, tree);

            // A box in the same formatting context goes where its margins put it, unless it has clearance
            let y = if item.is_in_same_bfc && !has_clearance && !margins_escape {
                committed_y_offset + active_collapsible_margin_set.collapse_with_set(top_margin_set).resolve()
            } else {
                space.y
            };

            item.computed_size = item_layout.size;
            item.can_be_collapsed_through = item_layout.margins_can_collapse_through && !has_clearance;
            let space_left = resolved_content_box_inset.left + space.insets[0];
            let space_right = container_outer_width - resolved_content_box_inset.right - space.insets[1];
            let mut location = Point {
                x: match direction {
                    Direction::Ltr => space_left + inset_offset.x + resolved_margin.left,
                    Direction::Rtl => space_right - final_size.width - resolved_margin.right + inset_offset.x,
                },
                y: y + inset_offset.y,
            };

            // Floats within the child are positioned relative to the child's border-top, so the
            // child's (margin-collapsed) position, rather than its relative offset, is added.
            #[cfg(feature = "float_layout")]
            if item.is_in_same_bfc {
                block_ctx.add_child_floated_content_height_contribution(
                    location.y - inset_offset.y + child_float_contribution,
                );
            }

            // Apply alignment. `justify-self` aligns the item's margin box within its alignment
            // container and takes precedence over legacy `text-align`, but auto margins (which have
            // already absorbed the free space) take precedence over `justify-self`.
            let has_auto_x_margin = item_margin.left.is_none() || item_margin.right.is_none();
            let item_outer_width = item_layout.size.width + resolved_margin.horizontal_axis_sum();
            if let (Some(justify_self), false) = (non_stretch_justify_self, has_auto_x_margin) {
                // The alignment container is the containing block, except that a box that avoids
                // floats aligns within the space they leave it.
                let free_x_space = container_inner_width - space.insets[0] - space.insets[1] - item_outer_width;

                let keyword = if matches!(justify_self.safety, AlignmentSafety::Safe) && free_x_space < 0.0 {
                    AlignItemsKeyword::Start
                } else {
                    justify_self.keyword
                };
                let align_to_end = match keyword {
                    AlignItemsKeyword::Center => None,
                    AlignItemsKeyword::End | AlignItemsKeyword::FlexEnd | AlignItemsKeyword::SelfEnd => Some(true),
                    _ => Some(false),
                };
                let offset = match align_to_end {
                    None => centered_offset(free_x_space, direction.is_rtl()),
                    Some(end) if end != direction.is_rtl() => free_x_space,
                    Some(_) => 0.0,
                };
                location.x = space_left + resolved_margin.left + inset_offset.x + offset;
            } else if non_stretch_justify_self.is_none() && !has_auto_x_margin {
                let free_x_space = container_inner_width - space.insets[0] - space.insets[1] - item_outer_width;
                if free_x_space > 0.0 {
                    let default_offset = match direction {
                        Direction::Ltr => 0.0,
                        Direction::Rtl => free_x_space,
                    };
                    let offset = legacy_alignment_offset(text_align, direction, free_x_space);
                    location.x += offset - default_offset;
                    // The used margins of an over-constrained box hold the free space too (CSS2.2 10.3.3)
                    resolved_margin.left += offset;
                    resolved_margin.right += free_x_space - offset;
                }
            }

            // A block container's first baseline is the first baseline of its first in-flow child
            // that has one. The child's relative offset does not affect it.
            if first_baseline.is_none() {
                let child_baseline =
                    child_first_baseline(item_layout.baselines.first, item_layout.size.height, item.overflow.y);
                first_baseline = child_baseline.map(|baseline| location.y - inset_offset.y + baseline);
            }

            // Defer `set_unrounded_layout` to the post-loop pass in `compute_inner` so that
            // `align-content` can shift `location.y` before the layout is committed to the tree.
            item.final_layout = Some(Layout {
                order: item.order,
                size: item_layout.size,
                #[cfg(feature = "content_size")]
                scrollable_overflow_rect: item_layout.scrollable_overflow_rect,
                scrollbar_size,
                location,
                padding: item.padding,
                border: item.border,
                margin: resolved_margin,
            });

            #[cfg(feature = "content_size")]
            {
                let contribution_location = if direction.is_rtl() {
                    Point {
                        x: container_outer_width - (location.x + final_size.width) - resolved_border.right,
                        y: location.y - resolved_border.top,
                    }
                } else {
                    Point { x: location.x - resolved_border.left, y: location.y - resolved_border.top }
                };
                inflow_overflow_rect = inflow_overflow_rect.union(compute_scrollable_overflow_contribution(
                    contribution_location,
                    final_size,
                    item_layout.scrollable_overflow_rect,
                    item.overflow,
                    item.contain,
                    is_scroll_container,
                ));
            }

            // Update first_child_top_margin_set
            //
            // The top margin of an item with clearance does not collapse with the container's top margin,
            // so clearance terminates collapsing without contributing the item's own margins.
            if is_collapsing_with_first_margin_set && has_clearance {
                is_collapsing_with_first_margin_set = false;
            } else if is_collapsing_with_first_margin_set {
                if item.can_be_collapsed_through {
                    first_child_top_margin_set = first_child_top_margin_set
                        .collapse_with_set(top_margin_set)
                        .collapse_with_set(bottom_margin_set);
                    escaped_bottom_margin = bottom_margin_set;
                } else {
                    first_child_top_margin_set = first_child_top_margin_set.collapse_with_set(top_margin_set);
                    is_collapsing_with_first_margin_set = false;
                }
            }

            // Update active_collapsible_margin_set
            if item.can_be_collapsed_through {
                active_collapsible_margin_set = active_collapsible_margin_set
                    .collapse_with_set(top_margin_set)
                    .collapse_with_set(bottom_margin_set);
                y_offset_for_absolute = y + item_layout.size.height;
            } else {
                committed_y_offset = location.y - inset_offset.y + item_layout.size.height;
                // A self-collapsing item with clearance is not collapsed through (its margins do not collapse
                // with margins of preceding siblings), but its top and bottom margins still collapse with each
                // other and with the margins of following siblings.
                if has_clearance && item_layout.margins_can_collapse_through {
                    // The element's border edge stays at the cleared position, but its collapsed margin
                    // extends below it: the border edge sits `top margin` inside the collapsed margin, so
                    // following content is offset by `collapsed margin - top margin` from the border edge.
                    committed_y_offset -= top_margin_set.resolve();
                    active_collapsible_margin_set = top_margin_set.collapse_with_set(bottom_margin_set);
                    active_margin_set_has_clearance = true;
                } else {
                    active_collapsible_margin_set = bottom_margin_set;
                    active_margin_set_has_clearance = false;
                }
                y_offset_for_absolute = committed_y_offset + active_collapsible_margin_set.resolve();
            }
        }
    }

    // The margins of a self-collapsing element with clearance do not collapse with the bottom
    // margin of the parent block: they extend the parent's content height instead of escaping it. Where all
    // the items are empty and their top margins went into the container's, what it carries out below them
    // is what they leave below them (`nsBlockFrame::ComputeFinalSize`)
    let last_child_bottom_margin_set = if active_margin_set_has_clearance {
        CollapsibleMarginSet::ZERO
    } else if is_collapsing_with_first_margin_set && own_margins_collapse_with_children.start {
        escaped_bottom_margin
    } else {
        active_collapsible_margin_set
    };
    let bottom_y_margin_offset = if active_margin_set_has_clearance {
        active_collapsible_margin_set.resolve()
    } else if own_margins_collapse_with_children.end {
        0.0
    } else {
        last_child_bottom_margin_set.resolve()
    };

    committed_y_offset += resolved_content_box_inset.bottom + bottom_y_margin_offset;
    let content_height = f32_max(0.0, committed_y_offset);
    (inflow_overflow_rect, content_height, first_child_top_margin_set, last_child_bottom_margin_set, first_baseline)
}
