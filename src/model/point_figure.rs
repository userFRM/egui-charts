//! Point & Figure (P&F) chart transformation.
//!
//! P&F charts remove time from the horizontal axis. Instead, each column
//! represents a sequence of rising Xs or falling Os. A new column starts
//! only when price reverses by at least `reversal_boxes * box_size`.
//!
//! Use [`to_pnf_columns`] to transform OHLCV bars into P&F columns.

use super::PriceBuilder;
use super::bar::Bar;
use super::range_bar::calculate_atr;
use chrono::{DateTime, Utc};

/// Configuration for Point & Figure chart transformation.
///
/// The two key parameters are `box_size` (price units per box) and
/// `reversal_boxes` (how many boxes of counter-movement trigger a new
/// column). The traditional default is a 1-box size with 3-box reversal.
///
/// ```
/// use chrono::{DateTime, Utc};
/// use egui_charts::model::{Bar, PointFigureConfig, to_pnf_columns};
///
/// let mut config = PointFigureConfig::new(1.0, 1).with_close_only();
/// config.one_step_back = true;
/// let bars: Vec<Bar> = [100.0, 101.0, 100.0, 101.0]
///     .into_iter()
///     .enumerate()
///     .map(|(i, close)| {
///         let time: DateTime<Utc> = DateTime::from_timestamp(i as i64 * 60, 0).unwrap();
///         Bar::new(time, close, close, close, close, 0.0)
///     })
///     .collect();
/// let columns = to_pnf_columns(&bars, &config);
/// assert_eq!(columns.len(), 2);
/// assert!(columns[1].stepped_back);
/// ```
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct PointFigureConfig {
    /// Box size in price units
    pub box_size: f64,
    /// Number of boxes required for reversal
    pub reversal_boxes: usize,
    /// Whether to use ATR for box size
    pub use_atr: bool,
    /// ATR period if using ATR-based boxes
    pub atr_period: usize,
    /// Traditional (high/low) or close-only method
    pub use_close: bool,
    /// With a reversal of one box, draw a reversal that follows a column of one symbol in that
    /// column instead of a new one. No effect at larger reversals.
    pub one_step_back: bool,
}

impl Default for PointFigureConfig {
    fn default() -> Self {
        Self {
            box_size: 1.0,
            reversal_boxes: 3,
            use_atr: false,
            atr_period: 14,
            use_close: false,
            one_step_back: false,
        }
    }
}

impl PointFigureConfig {
    /// Create a P&F config with explicit box size and reversal count.
    pub fn new(box_size: f64, reversal_boxes: usize) -> Self {
        Self {
            box_size,
            reversal_boxes,
            ..Default::default()
        }
    }

    /// Use ATR-derived box size instead of a fixed value.
    pub fn with_atr(mut self, period: usize) -> Self {
        self.use_atr = true;
        self.atr_period = period;
        self
    }

    /// Use close-only method instead of high/low.
    pub fn with_close_only(mut self) -> Self {
        self.use_close = true;
        self
    }
}

/// Direction of a P&F column.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ColumnDirection {
    /// Rising column (Xs)
    Up,
    /// Falling column (Os)
    Down,
}

/// A single column of Xs (up) or Os (down) in a P&F chart.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct PnfColumn {
    /// Starting price (bottom for Up, top for Down)
    pub start_price: f64,
    /// Ending price (top for Up, bottom for Down)
    pub end_price: f64,
    /// Direction of column
    pub direction: ColumnDirection,
    /// Ts when column started
    pub start_time: DateTime<Utc>,
    /// Ts when column ended (or current time if active)
    pub end_time: DateTime<Utc>,
    /// Box size used for this column
    pub box_size: f64,
    /// Inclusive number of boxes, saturated at `usize::MAX` when the count is larger.
    pub box_cnt: usize,
    /// The box at `start_price` holds the symbol of the other direction: under
    /// [`PointFigureConfig::one_step_back`], a reversal drew this column on from a column of
    /// that one symbol. `direction` is the direction of the boxes after it.
    pub stepped_back: bool,
}

/// Why [`PnfColumn::boxes`] did not list a column's box prices.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum PnfBoxesError {
    /// The start or end price is NaN or infinite.
    NonFiniteEndpoint,
    /// The box size is not a finite number above zero.
    InvalidBoxSize,
    /// The column holds this many boxes, more than the 2,000,000 it lists.
    TooManyBoxes(usize),
    /// The box prices could not be allocated.
    Allocation(std::collections::TryReserveError),
}

impl std::fmt::Display for PnfBoxesError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NonFiniteEndpoint => f.write_str("box prices need finite column endpoints"),
            Self::InvalidBoxSize => f.write_str("box prices need a finite box size above zero"),
            Self::TooManyBoxes(count) => write!(
                f,
                "column of {count} boxes exceeds the expansion limit of 2,000,000 boxes"
            ),
            Self::Allocation(error) => error.fmt(f),
        }
    }
}
impl std::error::Error for PnfBoxesError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Allocation(error) => Some(error),
            _ => None,
        }
    }
}

impl PnfColumn {
    /// Get the low price of the column
    pub fn low(&self) -> f64 {
        self.start_price.min(self.end_price)
    }

    /// Get the high price of the column
    pub fn high(&self) -> f64 {
        self.start_price.max(self.end_price)
    }

    /// Get all box prices in ascending price order.
    ///
    /// # Errors
    /// Returns an error for non-finite endpoints, an invalid box size, more than two million
    /// boxes, or an allocation failure. The column endpoints remain available without expansion.
    pub fn boxes(&self) -> Result<Vec<f64>, PnfBoxesError> {
        if !self.start_price.is_finite() || !self.end_price.is_finite() {
            return Err(PnfBoxesError::NonFiniteEndpoint);
        }
        if !(self.box_size > 0.0 && self.box_size.is_finite()) {
            return Err(PnfBoxesError::InvalidBoxSize);
        }
        let count = box_count(self.start_price, self.end_price, self.box_size);
        const MAX_BOXES: usize = 2_000_000;
        if count > MAX_BOXES {
            return Err(PnfBoxesError::TooManyBoxes(count));
        }
        let mut prices = Vec::new();
        prices
            .try_reserve_exact(count)
            .map_err(PnfBoxesError::Allocation)?;
        let low = self.low();
        prices.extend((0..count).map(|i| low + i as f64 * self.box_size));
        Ok(prices)
    }

    /// Check if column contains a specific price level
    pub fn contains(&self, price: f64) -> bool {
        price >= self.low() && price <= self.high()
    }
}

/// Convert bar data to Point and Figure columns
///
/// Returns no columns when the box size is not a positive finite number or the reversal is zero
/// boxes. Whitespace bars are skipped, as the chart skips them.
///
/// # Safety Limits
/// - At most the newest 5,000 columns
pub fn to_pnf_columns(data: &[Bar], config: &PointFigureConfig) -> Vec<PnfColumn> {
    // The box size, from ATR when the config asks for it
    let atr = if config.use_atr {
        calculate_atr(data, config.atr_period)
    } else {
        None
    };
    let box_size = atr.unwrap_or(config.box_size);
    if data.is_empty() || !(box_size > 0.0 && box_size.is_finite()) || config.reversal_boxes == 0 {
        return Vec::new();
    }

    let mut builder = PnfBuilder::new(box_size, config);
    for bar in data.iter().filter(|bar| !bar.is_whitespace()) {
        builder.push(bar);
    }
    builder.elements()
}

pub(crate) const MAX_COLUMNS: usize = 5_000;

/// Builds Point and Figure columns bar by bar; `box_size` must be a positive finite number and
/// the reversal at least one box. The column in progress is kept apart from the closed columns
/// and added by `elements`.
#[derive(Clone)]
pub(crate) struct PnfBuilder {
    box_size: f64,
    reversal_amount: f64,
    use_close: bool,
    /// Whether a reversal that follows a column of one box continues that column.
    one_step_back: bool,
    /// The column in progress; `None` until the first bar.
    curr_column: Option<PnfColumn>,
    columns: Vec<PnfColumn>,
}

impl PnfBuilder {
    pub(crate) fn new(box_size: f64, config: &PointFigureConfig) -> Self {
        Self {
            box_size,
            reversal_amount: box_size * config.reversal_boxes as f64,
            use_close: config.use_close,
            one_step_back: config.one_step_back && config.reversal_boxes == 1,
            curr_column: None,
            columns: Vec::new(),
        }
    }

    /// Closes `curr_column` and continues in `reversed`, or, one step back from a column of one
    /// box, draws the reversal's boxes on in `curr_column` after its one symbol.
    fn reverse(&mut self, curr_column: &mut PnfColumn, reversed: PnfColumn) {
        if self.one_step_back && curr_column.box_cnt == 1 {
            *curr_column = PnfColumn {
                start_price: curr_column.start_price,
                start_time: curr_column.start_time,
                box_cnt: reversed.box_cnt.saturating_add(1),
                stepped_back: true,
                ..reversed
            };
        } else {
            self.columns.push(std::mem::replace(curr_column, reversed));
        }
    }
}

impl PriceBuilder for PnfBuilder {
    type Element = PnfColumn;

    fn push(&mut self, bar: &Bar) {
        let (box_size, reversal_amount) = (self.box_size, self.reversal_amount);
        let Some(mut curr_column) = self.curr_column.take() else {
            // The first bar starts an up column of one box
            let initial_price = if self.use_close { bar.close } else { bar.high };
            self.curr_column = Some(PnfColumn {
                start_price: snap_to_box(initial_price, box_size),
                end_price: snap_to_box(initial_price, box_size),
                direction: ColumnDirection::Up,
                start_time: bar.time,
                end_time: bar.time,
                box_size,
                box_cnt: 1,
                stepped_back: false,
            });
            return;
        };
        let (high_price, low_price) = if self.use_close {
            (bar.close, bar.close)
        } else {
            (bar.high, bar.low)
        };

        match curr_column.direction {
            ColumnDirection::Up => {
                // Check for continuation (new highs)
                let new_high = snap_to_box(high_price, box_size);
                if new_high > curr_column.end_price {
                    curr_column.end_price = new_high;
                    curr_column.end_time = bar.time;
                    curr_column.box_cnt =
                        box_count(curr_column.start_price, curr_column.end_price, box_size);
                }

                // Check for reversal
                let new_low = snap_to_box(low_price, box_size);
                if curr_column.end_price - new_low >= reversal_amount {
                    // Complete current column and start new one
                    let reversed = PnfColumn {
                        start_price: curr_column.end_price - box_size,
                        end_price: new_low,
                        direction: ColumnDirection::Down,
                        start_time: bar.time,
                        end_time: bar.time,
                        box_size,
                        box_cnt: box_count(curr_column.end_price - box_size, new_low, box_size),
                        stepped_back: false,
                    };
                    self.reverse(&mut curr_column, reversed);
                }
            }
            ColumnDirection::Down => {
                // Check for continuation (new lows)
                let new_low = snap_to_box(low_price, box_size);
                if new_low < curr_column.end_price {
                    curr_column.end_price = new_low;
                    curr_column.end_time = bar.time;
                    curr_column.box_cnt =
                        box_count(curr_column.start_price, curr_column.end_price, box_size);
                }

                // Check for reversal
                let new_high = snap_to_box(high_price, box_size);
                if new_high - curr_column.end_price >= reversal_amount {
                    // Complete current column and start new one
                    let reversed = PnfColumn {
                        start_price: curr_column.end_price + box_size,
                        end_price: new_high,
                        direction: ColumnDirection::Up,
                        start_time: bar.time,
                        end_time: bar.time,
                        box_size,
                        box_cnt: box_count(curr_column.end_price + box_size, new_high, box_size),
                        stepped_back: false,
                    };
                    self.reverse(&mut curr_column, reversed);
                }
            }
        }
        self.curr_column = Some(curr_column);

        // Bound memory by dropping the oldest columns; the builder never reads them.
        if self.columns.len() == 2 * MAX_COLUMNS {
            self.columns.drain(..MAX_COLUMNS);
        }
    }

    fn elements(&self) -> Vec<PnfColumn> {
        let mut columns = self.columns.clone();
        columns.extend(self.curr_column.clone());
        columns.drain(..columns.len().saturating_sub(MAX_COLUMNS));
        columns
    }
}

// Check the floating count before converting: the inclusive endpoint can exceed `usize` too.
fn box_count(start: f64, end: f64, size: f64) -> usize {
    let steps = ((end - start).abs() / size).round();
    if steps >= usize::MAX as f64 {
        usize::MAX
    } else {
        steps as usize + 1
    }
}

/// Snap price to nearest box boundary
fn snap_to_box(price: f64, box_size: f64) -> f64 {
    (price / box_size).floor() * box_size
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_snap_to_box() {
        assert!((snap_to_box(10.5, 1.0) - 10.0).abs() < 0.01);
        assert!((snap_to_box(10.9, 1.0) - 10.0).abs() < 0.01);
        assert!((snap_to_box(11.0, 1.0) - 11.0).abs() < 0.01);
    }

    #[test]
    fn column_counts_saturate_without_losing_price_endpoints() {
        // Inclusive counts: 100..101 has two boxes; 100..150 at 1e-8 has 5,000,000,001.
        for (prices, size, expected) in [
            (vec![100.0, 101.0], 1.0, 2),
            (
                vec![100.0, 150.0],
                1e-8,
                5_000_000_001_u64.min(usize::MAX as u64) as usize,
            ),
            (vec![100.0, 1e20], 1.0, usize::MAX),
            (vec![100.0, -1e20], 1.0, usize::MAX),
            (vec![100.0, 97.0, -1e20], 1.0, usize::MAX),
            (vec![100.0, 97.0, 1e20], 1.0, usize::MAX),
        ] {
            let data: Vec<_> = prices
                .iter()
                .enumerate()
                .map(|(i, &p)| {
                    Bar::new(
                        DateTime::from_timestamp(i as i64, 0).unwrap(),
                        p,
                        p,
                        p,
                        p,
                        0.0,
                    )
                })
                .collect();
            let columns = to_pnf_columns(&data, &PointFigureConfig::new(size, 3));
            let last = columns.last().unwrap();
            assert_eq!(last.box_cnt, expected, "{prices:?} size {size}");
            assert_eq!(last.end_price, *prices.last().unwrap());
        }
    }

    /// One step back draws a one box reversal that follows a column of one symbol in that
    /// column. Boxes of 1 on the closes 100, 101, 100, 101: a rising column from 100 to 101, a
    /// fall to 100 that is one O, and a rise to 101 that either follows it in a column of its own
    /// or continues its column with an X. At a reversal of two boxes only the first column can
    /// hold one symbol, and the fall from 100 to 98 still starts a column.
    #[test]
    fn one_step_back_continues_a_column_of_one_symbol() {
        use ColumnDirection::{Down, Up};
        // (closes, reversal boxes, one step back, columns as (direction, start, end, stepped back))
        type Row<'a> = (
            &'a [f64],
            usize,
            bool,
            &'a [(ColumnDirection, f64, f64, bool)],
        );
        let swing = [100.0, 101.0, 100.0, 101.0];
        let rows: [Row; 3] = [
            (
                &swing,
                1,
                false,
                &[
                    (Up, 100.0, 101.0, false),
                    (Down, 100.0, 100.0, false),
                    (Up, 101.0, 101.0, false),
                ],
            ),
            (
                &swing,
                1,
                true,
                &[(Up, 100.0, 101.0, false), (Up, 100.0, 101.0, true)],
            ),
            (
                &[100.0, 98.0],
                2,
                true,
                &[(Up, 100.0, 100.0, false), (Down, 99.0, 98.0, false)],
            ),
        ];
        for (closes, reversal, one_step_back, expected) in rows {
            let data: Vec<_> = closes
                .iter()
                .enumerate()
                .map(|(i, &c)| {
                    let time = DateTime::from_timestamp(i as i64 * 60, 0).unwrap();
                    Bar::new(time, c, c, c, c, 0.0)
                })
                .collect();
            let config = PointFigureConfig {
                one_step_back,
                ..PointFigureConfig::new(1.0, reversal).with_close_only()
            };
            let columns: Vec<_> = to_pnf_columns(&data, &config)
                .iter()
                .map(|c| (c.direction, c.start_price, c.end_price, c.stepped_back))
                .collect();
            assert_eq!(
                columns, expected,
                "{closes:?} reversal {reversal}, {one_step_back}"
            );
        }
    }

    #[test]
    fn test_column_boxes() {
        for (start, end, size, expected) in [
            (
                100.0,
                105.0,
                1.0,
                Some(vec![100.0, 101.0, 102.0, 103.0, 104.0, 105.0]),
            ),
            (
                105.0,
                100.0,
                1.0,
                Some(vec![100.0, 101.0, 102.0, 103.0, 104.0, 105.0]),
            ),
            (100.0, 100.0, 1.0, Some(vec![100.0])),
            (100.0, 1e12, 1.0, None),
            (100.0, 1e20, 1.0, None),
            (100.0, 150.0, 1e-8, None),
            (100.0, 105.0, 0.0, None),
            (100.0, 105.0, f64::NAN, None),
            (100.0, f64::INFINITY, 1.0, None),
            (f64::NAN, 105.0, 1.0, None),
        ] {
            let column = PnfColumn {
                start_price: start,
                end_price: end,
                direction: ColumnDirection::Up,
                start_time: Utc::now(),
                end_time: Utc::now(),
                box_size: size,
                box_cnt: 1,
                stepped_back: false,
            };
            assert_eq!(column.boxes().ok(), expected, "{start}..{end} size {size}");
        }
    }
}
