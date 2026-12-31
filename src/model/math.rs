//! Price statistics shared by studies and drawings.

use crate::model::{Bar, PriceSource};

/// Least-squares line through the prices of a span of bars, against their
/// position in the span.
#[derive(Clone, Copy, Debug)]
pub(crate) struct LinearFit {
    /// Price change per bar.
    pub(crate) slope: f64,
    /// Fitted price at the first bar.
    pub(crate) intercept: f64,
    /// Standard deviation of the prices around the line (n - 1 denominator).
    pub(crate) sigma: f64,
    /// Share of the prices' variance the line explains.
    pub(crate) r_squared: f64,
    /// Pearson correlation of the prices with their position; `None` when
    /// the prices are flat.
    pub(crate) correlation: Option<f64>,
}

/// Means of the prices of a span of bars and of their positions in it, and
/// the sums of the products of their deviations from those means.
#[derive(Clone, Copy, Default)]
pub(crate) struct Moments {
    n: f64,
    mean_x: f64,
    mean_y: f64,
    sxx: f64,
    sxy: f64,
    syy: f64,
}

impl Moments {
    /// Moments of the `source` prices of `bars`: the mean, corrected for rounding, then the
    /// centred sums.
    pub(crate) fn of(bars: &[Bar], source: PriceSource) -> Self {
        let n = bars.len() as f64;
        if bars.is_empty() {
            return Self::default();
        }
        let price = |bar: &Bar| source.compute(bar.open, bar.high, bar.low, bar.close);
        let mean_x = (n - 1.0) / 2.0;
        let mean_y = bars.iter().map(price).sum::<f64>() / n;
        // Correct the rounding of the sum, so equal prices give their price as the mean.
        let mean_y = mean_y + bars.iter().map(|bar| price(bar) - mean_y).sum::<f64>() / n;
        let (mut sxx, mut sxy, mut syy) = (0.0, 0.0, 0.0);
        for (i, bar) in bars.iter().enumerate() {
            let (dx, dy) = (i as f64 - mean_x, price(bar) - mean_y);
            sxx += dx * dx;
            sxy += dx * dy;
            syy += dy * dy;
        }
        Self {
            n,
            mean_x,
            mean_y,
            sxx,
            sxy,
            syy,
        }
    }

    /// These moments with the price `y` of the next bar added (Welford's update).
    #[cfg(feature = "drawings")]
    pub(crate) fn with(&self, y: f64) -> Self {
        let n = self.n + 1.0;
        let (dx, dy) = (self.n - self.mean_x, y - self.mean_y);
        let (mean_x, mean_y) = (self.mean_x + dx / n, self.mean_y + dy / n);
        Self {
            n,
            mean_x,
            mean_y,
            sxx: self.sxx + dx * (self.n - mean_x),
            sxy: self.sxy + dx * (y - mean_y),
            syy: self.syy + dy * (y - mean_y),
        }
    }

    /// The least-squares line; `None` for fewer than two bars.
    pub(crate) fn fit(&self) -> Option<LinearFit> {
        if self.n < 2.0 {
            return None;
        }
        let slope = self.sxy / self.sxx;
        let residual = (self.syy - slope * self.sxy).max(0.0);
        // Prices are flat when they vary by no more than the rounding of their mean.
        let flat = self.syy <= 16.0 * self.n * (self.mean_y * f64::EPSILON).powi(2);
        Some(LinearFit {
            slope,
            intercept: self.mean_y - slope * self.mean_x,
            sigma: (residual / (self.n - 1.0)).sqrt(),
            // Flat prices are fitted exactly.
            r_squared: if flat { 1.0 } else { 1.0 - residual / self.syy },
            correlation: (!flat).then(|| self.sxy / (self.sxx * self.syy).sqrt()),
        })
    }
}

/// Volume-weighted mean of prices and the volume-weighted sum of squared deviations from
/// it, kept as running values so that a spread far below the price level does not cancel.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct WeightedPrices {
    volume: f64,
    price_volume: f64,
    origin: f64,
    /// Running mean relative to the first traded price, independent of the displayed VWAP.
    mean_offset: f64,
    /// Sum of volume times squared deviation from the current mean.
    squared_deviations: f64,
}

impl WeightedPrices {
    /// Adds `volume` traded at `price`.
    pub(crate) fn add(&mut self, price: f64, volume: f64) {
        let before_volume = self.volume;
        self.volume += volume;
        self.price_volume += price * volume;
        if before_volume == 0.0 {
            self.origin = price;
            self.mean_offset = 0.0;
        } else if volume != 0.0 && self.volume != 0.0 {
            let delta = (price - self.origin) - self.mean_offset;
            let weight = volume / self.volume;
            self.mean_offset += weight * delta;
            // Equivalent to West's update without subtracting the rounded updated mean.
            self.squared_deviations += delta * (before_volume * weight) * delta;
        }
    }

    /// `sum(price * volume) / sum(volume)`; `None` while the volume sums to zero.
    pub(crate) fn mean(&self) -> Option<f64> {
        (self.volume != 0.0).then_some(self.price_volume / self.volume)
    }

    /// Volume-weighted population standard deviation of the prices about their mean; `None`
    /// while the volume sums to zero.
    pub(crate) fn deviation(&self) -> Option<f64> {
        // Clamped: rounding can leave a tiny negative sum.
        (self.volume != 0.0).then(|| (self.squared_deviations / self.volume).max(0.0).sqrt())
    }
}

impl LinearFit {
    /// Distances of the upper and lower bounds above and below this line, fitted to `bars`:
    /// `deviations` standard deviations on each side, or on a side without one, the largest
    /// rise of a high above the line or fall of a low below it, at least 0. Non-finite highs
    /// and lows are skipped.
    pub(crate) fn bounds(&self, bars: &[Bar], deviations: [Option<f64>; 2]) -> [f64; 2] {
        let extreme = |residual: fn(&Bar, f64) -> f64| {
            bars.iter()
                .enumerate()
                .map(|(i, bar)| residual(bar, self.intercept + self.slope * i as f64))
                .filter(|r| r.is_finite())
                .fold(0.0, f64::max)
        };
        let [upper, lower] = deviations;
        [
            upper.map_or_else(|| extreme(|bar, fit| bar.high - fit), |k| k * self.sigma),
            lower.map_or_else(|| extreme(|bar, fit| fit - bar.low), |k| k * self.sigma),
        ]
    }
}
