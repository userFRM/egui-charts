//! Price source selection for chart series.
//!
//! Defines which price value to use for line-based chart calculations.

/// Price source for series calculations
#[derive(
    Clone, Copy, Debug, PartialEq, Eq, Hash, Default, serde::Serialize, serde::Deserialize,
)]
pub enum PriceSource {
    /// Opening price
    Open,
    /// Highest price
    High,
    /// Lowest price
    Low,
    /// Closing price (most common)
    #[default]
    Close,
    /// (High + Low) / 2
    HL2,
    /// (High + Low + Close) / 3
    HLC3,
    /// (Open + High + Low + Close) / 4
    OHLC4,
    /// (High + Low + Close + Close) / 4, the weighted close
    HLCC4,
}

impl PriceSource {
    /// Display label for the price source
    pub fn label(&self) -> &'static str {
        match self {
            Self::Open => "Open",
            Self::High => "High",
            Self::Low => "Low",
            Self::Close => "Close",
            Self::HL2 => "HL/2",
            Self::HLC3 => "HLC/3",
            Self::OHLC4 => "OHLC/4",
            Self::HLCC4 => "HLCC/4",
        }
    }

    /// All available price sources, in the order saved choice indices count them: a new
    /// source is appended, so an index saved earlier keeps its source.
    pub fn all() -> [Self; 8] {
        [
            Self::Open,
            Self::High,
            Self::Low,
            Self::Close,
            Self::HL2,
            Self::HLC3,
            Self::OHLC4,
            Self::HLCC4,
        ]
    }

    /// Compute the price value from OHLC data
    pub fn compute(&self, open: f64, high: f64, low: f64, close: f64) -> f64 {
        match self {
            Self::Open => open,
            Self::High => high,
            Self::Low => low,
            Self::Close => close,
            Self::HL2 => (high + low) / 2.0,
            Self::HLC3 => (high + low + close) / 3.0,
            Self::OHLC4 => (open + high + low + close) / 4.0,
            Self::HLCC4 => (high + low + close + close) / 4.0,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::PriceSource;

    /// Study choice inputs save an index into `all()`, so the weighted close comes last and
    /// every earlier index keeps its source.
    #[test]
    fn weighted_close_is_appended_after_the_saved_sources() {
        use PriceSource::*;
        assert_eq!(
            PriceSource::all(),
            [Open, High, Low, Close, HL2, HLC3, OHLC4, HLCC4]
        );
        // (10.5 + 2.25 + 5.125 + 5.125) / 4 = 23 / 4.
        assert_eq!(HLCC4.compute(1.0, 10.5, 2.25, 5.125), 5.75);
        assert_eq!(HLCC4.label(), "HLCC/4");
    }
}
