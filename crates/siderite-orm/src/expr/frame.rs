//! Window frames: `ROWS BETWEEN ..` and `RANGE BETWEEN ..`.
//!
//! ```ignore
//! // Moving sum over the current row and the two before it.
//! let moving = Window::over(WindowFunc::Aggregate(Sum::of(Book::likes)))
//!     .order_by([Book::id.asc()])
//!     .rows(FrameBound::Preceding(2), FrameBound::CurrentRow);
//! ```

use super::window::{Window, WindowFunc};

/// How a frame measures its bounds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FrameUnits {
    /// Physical rows (`ROWS`).
    Rows,
    /// Values of the single ordering term (`RANGE`); peers share a frame.
    Range,
}

/// One end of a frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FrameBound {
    /// `UNBOUNDED PRECEDING`: the first row of the partition.
    UnboundedPreceding,
    /// `n PRECEDING`: `n` rows (or ordering units) before the current row.
    Preceding(u32),
    /// `CURRENT ROW` (with `RANGE`: the current row and its peers).
    CurrentRow,
    /// `n FOLLOWING`: `n` rows (or ordering units) after the current row.
    Following(u32),
    /// `UNBOUNDED FOLLOWING`: the last row of the partition.
    UnboundedFollowing,
}

impl FrameBound {
    /// Position on the axis from the partition start to its end, so that a
    /// frame is valid when `start <= end`.
    fn rank(self) -> i64 {
        match self {
            Self::UnboundedPreceding => i64::MIN,
            Self::Preceding(n) => -i64::from(n),
            Self::CurrentRow => 0,
            Self::Following(n) => i64::from(n),
            Self::UnboundedFollowing => i64::MAX,
        }
    }

    /// Whether the bound is an offset from the current row.
    pub fn is_offset(self) -> bool {
        matches!(self, Self::Preceding(_) | Self::Following(_))
    }
}

/// A window frame: units and both bounds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Frame {
    /// `ROWS` or `RANGE`.
    pub units: FrameUnits,
    /// First row of the frame.
    pub start: FrameBound,
    /// Last row of the frame.
    pub end: FrameBound,
}

impl Window {
    /// Evaluate the function over a `ROWS BETWEEN start AND end` frame.
    #[must_use]
    pub fn rows(self, start: FrameBound, end: FrameBound) -> Self {
        let units = FrameUnits::Rows;
        self.with_frame(Frame { units, start, end })
    }

    /// Evaluate the function over a `RANGE BETWEEN start AND end` frame.
    /// Offsets need exactly one numeric ordering term.
    #[must_use]
    pub fn range(self, start: FrameBound, end: FrameBound) -> Self {
        let units = FrameUnits::Range;
        self.with_frame(Frame { units, start, end })
    }

    fn with_frame(mut self, frame: Frame) -> Self {
        self.frame = Some(frame);
        self
    }

    /// Why this window's frame cannot be compiled, if it cannot.
    ///
    /// Returns:
    ///     `None` when there is no frame or the frame is valid.
    pub fn frame_error(&self) -> Option<&'static str> {
        let frame = self.frame?;
        use WindowFunc as F;
        let framed = matches!(
            self.func,
            F::Aggregate(_) | F::FirstValue(_) | F::LastValue(_)
        );
        if !framed {
            return Some(
                "frames apply to aggregate, FIRST_VALUE and LAST_VALUE \
                 windows only",
            );
        }
        if frame.start == FrameBound::UnboundedFollowing
            || frame.end == FrameBound::UnboundedPreceding
            || frame.start.rank() > frame.end.rank()
        {
            return Some("window frame starts after it ends");
        }
        let offsets = frame.start.is_offset() || frame.end.is_offset();
        let range = frame.units == FrameUnits::Range;
        if range && offsets && self.order_by.len() != 1 {
            return Some("RANGE offsets need exactly one ordering term");
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::FrameBound::{CurrentRow, Following, Preceding};
    use super::*;
    use crate::expr::{Expr, RowNumber, Sum};
    use crate::plan::OrderExpr;

    fn sum() -> Window {
        Window::over(WindowFunc::Aggregate(Sum::of(Expr::col("x"))))
    }

    fn by_x() -> [OrderExpr; 1] {
        [Expr::col("x").asc()]
    }

    #[test]
    fn valid_frames_pass() {
        let ok = sum().rows(Preceding(2), CurrentRow);
        assert_eq!(ok.frame_error(), None);
        let ok = sum().order_by(by_x()).range(Preceding(5), Following(5));
        assert_eq!(ok.frame_error(), None);
        assert_eq!(sum().frame_error(), None);
    }

    #[test]
    fn invalid_frames_are_reported() {
        let backwards = sum().rows(CurrentRow, Preceding(1));
        assert!(backwards.frame_error().is_some());
        let end = FrameBound::UnboundedFollowing;
        let unbounded = sum().rows(end, end);
        assert!(unbounded.frame_error().is_some());
        let ranked = RowNumber::new().rows(CurrentRow, CurrentRow);
        assert!(ranked.frame_error().is_some());
        let unordered = sum().range(Preceding(1), CurrentRow);
        assert!(unordered.frame_error().is_some());
    }
}
