//! Staple studies compared bar by bar with series computed independently from their published
//! definitions.
//!
//! `reference/expected.txt` holds one line per compared output line: the row name, the line index and one
//! token per fixture bar, `-` where the study has no value. The values were computed once in exact
//! rational arithmetic, with square roots to 40 digits, from the published definitions (Wilder 1978
//! for RSI, ATR, the directional indicators, and the Commodity Selection Index; Appel for MACD, PPO and
//! the Percentage Volume Oscillator; Bollinger; Lambert
//! 1980 for CCI; Quong and Soudack for MFI; Chande 1995 for Aroon; Hull; Chaikin; Lane; Williams;
//! Donchian; Hosoda; ordinary least squares; population standard deviation; Granville for OBV;
//! Chaikin for the Accumulation/Distribution line and volatility; Bill Williams; Larry Williams for the Ultimate
//! Oscillator; Elder for Force Index and Elder Ray; Botes and Siepman for the Vortex indicator; Dreiss for the
//! Choppiness Index; Hutson for TRIX; Dorsey for the Mass Index; Chande for the Chande Momentum Oscillator;
//! Coppock) on the same fixture, and rounded to 12 significant digits. Volume signs use exact integer comparisons; the
//! volatility rows use decimal logarithms at 50-digit precision. Calendar-window rows are
//! hand-calculated over an inclusive 364-day window for 52W HL% and over one calendar year of
//! dates, the same date a year earlier included, for 52 Week High/Low.
//!
//! The rows of later studies come from these definitions, in the same arithmetic:
//!
//! - Bill Williams for the Accelerator Oscillator and the Alligator; Chande for the Aroon Oscillator;
//!   Bollinger for BBTrend; Chaikin for the Chaikin Oscillator; Klinger's oscillator of signed
//!   volume, the short minus the long EMA of each bar's volume taken positive when its typical
//!   price is unchanged or higher; Elder for Bull Bear Power; Martin 1989
//!   for the Ulcer Index; the simple average of the bar range for the Average Daily Range; up and down
//!   bars against their open for the Advance/Decline Ratio of bars; the detrended price oscillator of
//!   the conventional definition, aligned and centred.
//! - Swenlin for the Price Momentum Oscillator; Pring for the Special K, whose 725-bar warm-up needs a
//!   1000-bar series of its own; Spearman for the RCI Ribbon; Dorsey for the Relative Volatility Index;
//!   Blau for the SMI Ergodic lines; Lambert's CCI of the close for Woodies CCI, and of the typical
//!   price for a Woodies CCI whose source is the typical price.
//! - Chande and Kroll 1994 for the Chande Kroll Stop; Wilder's volatility system for the Volatility Stop;
//!   the median of the bar midpoints with ATR bands for the Median; the angle of the 34-bar EMA for the
//!   Chop Zone.
//! - The conventional floor-trader pivot points with Tom DeMark's and Nick Stott's Camarilla levels,
//!   from the previous period of UTC dates; the time-weighted mean of ohlc4 and Berkowitz, Logue and
//!   Noser's volume-weighted mean of hlc3 since an anchor bar, with bands at one, two and three
//!   volume-weighted population standard deviations of hlc3 since that bar, or multiples of a
//!   percentage of the mean.
//! - Time-study rows run on hand-built series in calendar time: 24-hour volume over the bars opening
//!   in the last 24 hours; relative volume at time as the cumulative or single-bar volume over its
//!   mean at the same offset into the previous periods (the last earlier bar of a period at that
//!   offset, zero before its first bar, trading days from the exchange zone and session); seasonality
//!   as the mean and population standard deviation of the same calendar month's percentage changes in
//!   earlier years, applied to the previous month's close; and trading sessions as bar opens in
//!   `[start, end)` exchange time, overnight when the end is not after the start, across daylight
//!   saving changes.
//! - Event-study rows run on the fixture and on hand-built series: Williams fractals by Bill Williams'
//!   five-bar rule with up to four equal highs (lows) before the fractal bar, pivot highs and lows by
//!   the conventional left/right window with the newest of equal extremes as the pivot, gaps by the
//!   conventional zone rule (a gap of at least a percentage of the 14-bar mean range, closed or
//!   shrunk by the first bar to enter it), and RSI divergences by comparing consecutive Wilder RSI
//!   pivots with the price at the same bars.
//! - The simple average of the source or the exponential average seeded with the mean of the first
//!   values for the Keltner middle line, with bands of Wilder's average true range, the bar's true
//!   range (high minus low on the first bar) or Wilder's average of the bar range over the middle
//!   line's length; the simple averages of the highs and of the lows for the MA Channel; and
//!   separate upper and lower residual deviations for the regression channel, or with a deviation
//!   switched off, the largest rise of a high above the line or fall of a low below it.
//! - McGinley for the McGinley Dynamic; Appel's MACD over simple averages; Wilder's true range under
//!   simple, exponential and weighted averages.
//! - Wilder for Parabolic SAR, started on the second bar by a strict close comparison, each bar
//!   tested for a reversal before the SAR is limited to the two previous bars, and a reversal
//!   starting from the farther of the old extreme and the bar's own high or low.
//!
//! Where a definition leaves a convention open, the expected series follows the one the study
//! documents (EMA and MACD seed each exponential average with the mean of its first values, PPO and the Percentage Volume Oscillator
//! seed their EMAs with the mean of the first values and their signal with the mean of the first
//! values of the oscillator, Force Index, Elder Ray, Bull Bear Power, TRIX and the Mass Index seed their EMAs with the mean of
//! their first values, the Klinger Oscillator counts the first bar's volume as falling and seeds its EMAs with the mean of their first values, the Envelopes EMA and the Chaikin volatility and Chaikin Oscillator EMAs seed with their first input, an
//! Accumulation/Distribution bar with a high equal to its low adds nothing, a Balance of Power bar with a high equal
//! to its low has no value and its average skips it, the Price Momentum Oscillator's smoothings
//! and signal seed with the mean of their first inputs, the Relative Volatility Index and SMI Ergodic EMAs seed with
//! their first input, an unchanged close counts as a falling bar in the Relative Volatility Index
//! and as a down body in Bollinger Bars,
//! the Money Flow Index assigns the first bar's flow to both positive and negative sums, and Parabolic
//! SAR reverses when the price crosses it, not on a touch), otherwise a published one (Wilder's first true range is high minus
//! low, Keltner's EMA seeds with the SMA of the first closes, Supertrend starts in a down trend on
//! the upper band at its first ATR). Where no published rule settles it, the series pins the
//! study's current behaviour: an Aroon tie counts the most recent bar, and Parabolic SAR takes its first direction from the first two closes (up
//! on a tie), starts at the first bar's low or high and takes its first extreme point from the
//! first two bars. The Chaikin volatility starts once its average and its change both have their full
//! length; the windows of the Vortex indicator and Ultimate Oscillator start at the
//! second bar, the first with a previous close; the Choppiness Index window starts at the first
//! bar, whose true range is its high minus its low. A bar of the Advance/Decline Ratio of bars that
//! closes at its open counts as up, and a window without a down bar gives its number of up bars.
//! The Median takes the nearest-rank median (the lower middle value for an even length) and seeds its EMA
//! with the mean of the first medians, the Chop Zone seeds its EMA with the mean of the first 34 closes,
//! and the Volatility Stop starts at the first close in an uptrend and uses the bar's true range as its
//! band until its ATR has a full length. The McGinley Dynamic starts at the first close; a
//! MACD signal averages the MACD values only, under either formula; ATR's
//! simple, exponential and weighted smoothings start on the period-th true range, the exponential one at
//! their mean; a Chandelier Exit value needs a full lookback window.
//! The Rank Correlation Index starts on the bar after its first full window; the RCI Ribbon
//! starts on the full window itself.
//! SuperTrend has no value on the first bar.

use crate::model::Bar;
use crate::studies::{
    ADX, ATR, AccumulationDistribution, Aroon, AtrSmoothing, AwesomeOscillator, BalanceOfPower,
    BollingerBands, BollingerBandsWidth, CCI, ChaikinMoneyFlow, ChaikinVolatility,
    ChandeMomentumOscillator, ChandelierExit, ChoppinessIndex, CommoditySelectionIndex,
    CoppockCurve, DEMA, DirectionalMovement, DonchianChannels, EMA, ElderRay, EnvelopeAverage,
    Envelopes, ForceIndex, HL2, HLC3, HMA, IchimokuCloud, Indicator, IndicatorValue,
    KeltnerChannels, LinearRegression, LinearRegressionSlope, MACD, MassIndex, MedianPrice,
    MoneyFlowIndex, NetVolume, OHLC4, OnBalanceVolume, ParabolicSAR, ParkinsonVol, PercentB,
    PercentageVolumeOscillator, PriceOscillator, RSI, RateOfChange, SMA, StandardDeviation,
    Stochastic, SuperTrend, TEMA, TRIX, TrueRange, TypicalPrice, UltimateOscillator, VWMA,
    VortexIndicator, WMA, Week52HighLow, Week52HighLowLevels, WeightedClose, WilliamsR,
    ZeroTrendVol,
};
use crate::studies::{
    AcceleratorOscillator, AdvanceDeclineRatioBars, AroonOscillator, AverageDailyRange, BBTrend,
    BullBearPower, ChaikinOscillator, DetrendedPriceOscillator, KlingerOscillator, KnowSureThing,
    RankCorrelationIndex, RelativeVigorIndex, StochasticRSI, UlcerIndex,
};
use crate::studies::{
    BollingerBars, ChandeKrollStop, ChopZone, Median, VolatilityStop, WilliamsAlligator,
};
use crate::studies::{Gaps, PivotPointsHighLow, RsiDivergence, WilliamsFractals};
use crate::studies::{KeltnerBand, MAChannel, McGinleyDynamic, OscillatorAverage};
use crate::studies::{
    PriceMomentumOscillator, PringsSpecialK, RciRibbon, RelativeVolatilityIndex,
    SMIErgodicIndicator, SMIErgodicOscillator, WoodiesCCI,
};
use chrono::{TimeZone, Utc};

const EXPECTED: &str = include_str!("reference/expected.txt");

#[test]
fn catalogue_input_schemas_round_trip_the_current_calculation() {
    let bars = fixture();
    let factory = crate::studies::IndicatorFactory::new();
    for name in factory.list() {
        let mut study = factory.create(&name).unwrap();
        study.calculate(&bars);
        let before = format!("{:?}", study.values());
        for input in study.inputs() {
            assert!(input.accepts(&input.value), "{name}: {}", input.id);
            study
                .set_input(&input.id, input.value)
                .unwrap_or_else(|error| panic!("{name}: {}: {error}", input.id));
        }
        study.calculate(&bars);
        assert_eq!(format!("{:?}", study.values()), before, "{name}");
    }
}

#[test]
fn editing_an_input_invalidates_values_and_preserves_other_inputs() {
    use crate::studies::InputValue;
    let bars: Vec<_> = [2.0, 4.0, 8.0]
        .into_iter()
        .enumerate()
        .map(|(i, p)| Bar::new(Utc.timestamp_opt(i as i64, 0).unwrap(), p, p, p, p, 1.0))
        .collect();
    let mut study = BollingerBands::new(3, 2.0);
    study.calculate(&bars);
    study.set_input("period", InputValue::Length(2)).unwrap();
    assert!(study.values().is_empty());
    study.calculate(&bars);
    assert_eq!(study.values().value(0, 2), Some(10.0));
    assert!(
        study
            .set_input("std_dev", InputValue::Number(f64::NAN))
            .is_err()
    );
    assert_eq!(study.values().value(0, 2), Some(10.0));
    assert!(study.set_input("period", InputValue::Length(0)).is_err());
    assert_eq!(
        study
            .inputs()
            .iter()
            .find(|input| input.id == "std_dev")
            .unwrap()
            .value,
        InputValue::Number(2.0)
    );
}

#[test]
fn bands_store_aligned_columns_through_warmup_and_corrections() {
    let mut bars: Vec<_> = [2.0, 4.0, 8.0]
        .into_iter()
        .enumerate()
        .map(|(i, p)| Bar::new(Utc.timestamp_opt(i as i64, 0).unwrap(), p, p, p, p, 1.0))
        .collect();
    let mut study = BollingerBands::new(2, 2.0);
    study.calculate(&bars);
    // Means 3 and 6, population deviations 1 and 2, and two-deviation bands.
    let expected = [[5.0, 10.0], [3.0, 6.0], [1.0, 2.0]];
    assert_eq!(study.values().columns().len(), 3);
    for (column, expected) in study.values().columns().iter().zip(expected) {
        assert_eq!(column.len(), bars.len());
        assert!(column[0].is_nan());
        assert_eq!(column[1..], expected);
    }
    bars[2].close = 10.0;
    study.update(&bars, 2);
    // The corrected window [4, 10] has mean 7 and population deviation 3.
    assert_eq!(
        (0..3)
            .map(|line| study.values().value(line, 2).unwrap())
            .collect::<Vec<_>>(),
        [13.0, 7.0, 1.0]
    );
}

/// Bollinger Bands with a weighted or exponential basis on closes 2, 4, 8 and then 2, 4, 10:
/// the middle is the chosen average, the deviation stays the population deviation about the
/// window's simple mean (1, then 2 or 3), batch, incremental and as an edited input agree.
#[test]
fn bollinger_basis_replaces_the_middle_and_keeps_the_deviation() {
    use crate::studies::{AverageType, InputValue};
    let close = |closes: [f64; 3]| -> Vec<Bar> {
        closes
            .into_iter()
            .enumerate()
            .map(|(i, p)| Bar::new(Utc.timestamp_opt(i as i64, 0).unwrap(), p, p, p, p, 1.0))
            .collect()
    };
    let (mut bars, near) = (close([2.0, 4.0, 8.0]), |a: f64, b: f64| {
        (a - b).abs() < 1e-12
    });
    // Middles at bars 1 and 2, then at bar 2 once its close is 10. WMA(2) weighs 1 and 2:
    // (2 + 8) / 3, (4 + 16) / 3, (4 + 20) / 3. EMA(2) has alpha 2/3 and the mean of the
    // first two closes, 3, as seed on bar 1: 3 + (8 - 3) * 2/3 = 19/3, 3 + (10 - 3) * 2/3 = 23/3.
    let cases = [
        (AverageType::Weighted, 2, [10.0 / 3.0, 20.0 / 3.0, 8.0]),
        (AverageType::Exponential, 1, [3.0, 19.0 / 3.0, 23.0 / 3.0]),
    ];
    for (basis, choice, [first, second, corrected]) in cases {
        let mut study = BollingerBands::new(2, 2.0).with_basis(basis);
        study.calculate(&bars);
        let mut edited = BollingerBands::new(2, 2.0);
        edited
            .set_input("basis", InputValue::Choice(choice))
            .unwrap();
        edited.calculate(&bars);
        for study in [&study, &edited] {
            assert!(study.values().value(1, 0).is_none());
            for (bar, middle, deviation) in [(1, first, 1.0), (2, second, 2.0)] {
                assert!(near(study.values().value(1, bar).unwrap(), middle));
                assert!(near(
                    study.values().value(0, bar).unwrap(),
                    middle + 2.0 * deviation
                ));
                assert!(near(
                    study.values().value(2, bar).unwrap(),
                    middle - 2.0 * deviation
                ));
            }
        }
        bars[2].close = 10.0;
        study.update(&bars, 2);
        assert!(near(study.values().value(1, 2).unwrap(), corrected));
        assert!(near(study.values().value(0, 2).unwrap(), corrected + 6.0));
        assert!(near(study.values().value(2, 2).unwrap(), corrected - 6.0));
        bars = close([2.0, 4.0, 8.0]);
    }
}

/// The width of Bollinger Bands(2, 2) over closes 2, 4, 10, 10, 12 is 4 * deviation / mean:
/// 400/3, 1200/7, 0 and 400/11 from bar 1. Its highest and lowest over a lookback, each window
/// ending at the bar, are read off by hand from bar `lookback - 1`, the first bar whose window
/// spans the lookback, and a bar with no close is skipped as if absent.
#[test]
fn bollinger_width_extrema_match_hand_windows() {
    let (a, b, c) = (400.0 / 3.0, 1200.0 / 7.0, 400.0 / 11.0);
    let nan = f64::NAN;
    let bars = |closes: [f64; 5]| -> Vec<Bar> {
        closes
            .into_iter()
            .enumerate()
            .map(|(i, p)| Bar::new(Utc.timestamp_opt(i as i64, 0).unwrap(), p, p, p, p, 1.0))
            .collect()
    };
    let check = |study: &BollingerBandsWidth, expected: [[f64; 5]; 3]| {
        for (line, expected) in expected.iter().enumerate() {
            for (bar, want) in expected.iter().enumerate() {
                let got = study.values().value(line, bar);
                match got {
                    Some(got) => assert!((got - want).abs() < 1e-9, "line {line} bar {bar}"),
                    None => assert!(want.is_nan(), "line {line} bar {bar}"),
                }
            }
        }
    };
    let mut data = bars([2.0, 4.0, 10.0, 10.0, 12.0]);
    let mut study = BollingerBandsWidth::new(2, 2.0).with_lookbacks(2, 3);
    study.calculate(&data);
    check(
        &study,
        [
            [nan, a, b, 0.0, c],
            [nan, a, b, b, c],
            [nan, nan, a, 0.0, 0.0],
        ],
    );
    // A corrected bar 3 gives widths nan, a, b, c, 0.
    data[3].close = 12.0;
    study.update(&data, 3);
    check(
        &study,
        [
            [nan, a, b, c, 0.0],
            [nan, a, b, b, c],
            [nan, nan, a, c, 0.0],
        ],
    );
    // Without bar 2 the widths of the kept bars 0, 1, 3, 4 are nan, a, b, c.
    let skipped = bars([2.0, 4.0, nan, 10.0, 12.0]);
    study.calculate(&skipped);
    check(
        &study,
        [
            [nan, a, nan, b, c],
            [nan, a, nan, b, b],
            [nan, nan, nan, a, c],
        ],
    );
    // With the lookbacks the other way round the highest waits for its 3 bars.
    let mut swapped = BollingerBandsWidth::new(2, 2.0).with_lookbacks(3, 2);
    swapped.calculate(&bars([2.0, 4.0, 10.0, 10.0, 12.0]));
    check(
        &swapped,
        [
            [nan, a, b, 0.0, c],
            [nan, nan, b, b, b],
            [nan, a, a, 0.0, 0.0],
        ],
    );
}

/// 150 bars of a seeded 64-bit LCG walk in whole ticks of 0.25, so every price is exact in binary:
/// rising to bar 74, falling after, a random opening offset on bars ending in 5 (so the true range
/// exceeds the bar range on some of them), flat on bars 110 to 114.
fn fixture() -> Vec<Bar> {
    let mut state: u64 = 0x5EED;
    let mut rnd = || {
        state = state
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        (state >> 33) as i64
    };
    let mut prev = 400_i64;
    (0..150)
        .map(|i| {
            let (open, high, low, close, volume) = if (110..115).contains(&i) {
                (prev, prev, prev, prev, 5_000)
            } else {
                let drift = if i < 75 { 1 } else { -1 };
                let open = prev + if i % 10 == 5 { rnd() % 17 - 8 } else { 0 };
                let close = open + rnd() % 9 - 4 + drift;
                let high = open.max(close) + rnd() % 5;
                let low = open.min(close) - rnd() % 5;
                (open, high, low, close, 1_000 + rnd() % 9_000)
            };
            prev = close;
            Bar {
                time: Utc.timestamp_opt(1_700_000_000 + i * 60, 0).unwrap(),
                open: open as f64 / 4.0,
                high: high as f64 / 4.0,
                low: low as f64 / 4.0,
                close: close as f64 / 4.0,
                volume: volume as f64,
                colors: None,
                payload: None,
            }
        })
        .collect()
}

/// Ratios have price degree zero; CSI has degree one through ATR. Rescaling a price or volume
/// unit must not change which bars have values, including the studies that read these outputs.
#[test]
fn small_range_studies_are_invariant_to_price_and_volume_units() {
    // Unequal moves avoid ambiguous directional ties introduced by rescaling binary floats.
    let bars: Vec<_> = (0..600)
        .map(|i| {
            let p = 20.0 + (i as f64 * 0.31).sin() * 3.0 + i as f64 * 0.005;
            Bar::new(
                Utc.timestamp_opt(1_700_000_000 + i * 300, 0).unwrap(),
                p - 0.13,
                p + 0.51,
                p - 0.73,
                p,
                100.0 + (i % 37) as f64,
            )
        })
        .collect();
    let factory = crate::studies::IndicatorFactory::new();
    let mut failures = Vec::new();
    for (name, price_degree) in [
        ("Stochastic", 0),
        ("Williams %R", 0),
        ("UO", 0),
        ("CCI", 0),
        ("ADX", 0),
        ("DMI", 0),
        ("ADX Breakout", 0),
        ("CSI", 1),
        ("StochRSI", 0),
        ("ROC", 0),
        ("BBW", 0),
        ("52W HL%", 0),
        ("MFI", 0),
        ("Technical Ratings", 0),
        ("VWAP", 1),
        ("AVWAP", 1),
        ("VWAP Auto Anchored", 1),
    ] {
        let mut data = bars.clone();
        if name == "52W HL%" {
            for (i, bar) in data.iter_mut().enumerate() {
                bar.time = bars[0].time + chrono::Duration::days(i as i64 * 4);
            }
        }
        let mut base = factory.create(name).unwrap();
        base.calculate(&data);
        assert!(
            (0..data.len()).any(|bar| base.values().value(0, bar).is_some()),
            "{name}"
        );
        for (price_scale, volume_scale) in [(1e-12_f64, 1.0), (1e-17, 1.0), (1e12, 1.0)]
            .into_iter()
            .chain((price_degree == 1).then_some((1.0, 1e-14)))
        {
            let scaled: Vec<_> = data
                .iter()
                .map(|b| Bar {
                    open: b.open * price_scale,
                    high: b.high * price_scale,
                    low: b.low * price_scale,
                    close: b.close * price_scale,
                    volume: b.volume * volume_scale,
                    ..b.clone()
                })
                .collect();
            let mut study = factory.create(name).unwrap();
            study.calculate(&scaled);
            let factor = price_scale.powi(price_degree);
            for line in 0..base.line_count() {
                for bar in 0..data.len() {
                    let want = base.values().value(line, bar);
                    let got = study.values().value(line, bar).map(|v| v / factor);
                    let ok = match (want, got) {
                        (Some(w), Some(g)) => (g - w).abs() <= 1e-6 * w.abs() + 1e-9,
                        (None, None) => true,
                        _ => false,
                    };
                    if !ok {
                        failures.push(format!("{name} line {line}, price {price_scale}, volume {volume_scale}, bar {bar}: {got:?}, expected {want:?}"));
                        break;
                    }
                }
            }
        }
    }
    // Direct rational calculations at bar 100 of the quarter-tick fixture, every price in units
    // of 1e-12 so that its ranges sit below the former absolute floors: the 14-bar high/low
    // range gives K = 200/9 and R = K - 100; CCI uses the last 20 typical prices.
    let bars: Vec<_> = fixture()
        .into_iter()
        .map(|b| Bar {
            open: b.open * 1e-12,
            high: b.high * 1e-12,
            low: b.low * 1e-12,
            close: b.close * 1e-12,
            ..b
        })
        .collect();
    for (mut study, want) in [
        (
            Box::new(WilliamsR::default()) as Box<dyn Indicator>,
            -700.0 / 9.0,
        ),
        (Box::new(Stochastic::new(14, 1, 1)), 200.0 / 9.0),
        (Box::new(CCI::default()), -62000.0 / 759.0),
        (Box::new(RateOfChange::new(14)), -100.0 / 77.0),
    ] {
        study.calculate(&bars);
        assert!((study.values().value(0, 100).unwrap() - want).abs() < 1e-9);
    }
    let mut roc = RateOfChange::new(1);
    let zero = [0.0, 2.0, 4.0].map(|p| Bar::new(chrono::DateTime::UNIX_EPOCH, p, p, p, p, 1.0));
    roc.calculate(&zero);
    assert_eq!(roc.values().value(0, 1), None);
    assert_eq!(roc.values().value(0, 2), Some(100.0));
    assert!(failures.is_empty(), "\n{}", failures.join("\n"));
}

/// The colour bands of the Chop Zone (0 steepest rise to 8 steepest fall) and the trend of the
/// Volatility Stop on the fixture, computed independently from the same definitions as the
/// expected rows, one character per bar, `-` where the bar has no colour. A Chop Zone bar without
/// an angle, before its lengths fill or where its 30-bar range is zero, has a flat column.
#[test]
fn chop_zone_and_volatility_stop_colour_bars_by_their_definitions() {
    let bars = fixture();
    let cases: [(Box<dyn Indicator>, &str, &str); 3] = [
        (
            Box::new(ChopZone::default()),
            "012345678",
            "444444444444444444444444444444444400000000000000000000000000000000000000000000000003088888888682036888888754888888888888888888888888888888888888888888",
        ),
        (
            Box::new(VolatilityStop::default()),
            "ud",
            "uuuuuddddduuuuuuuuuudddddddddddddduuuuuuuuuuuuuuuuuuuuuuuuuuuuuuuuuuuuuuuuuuuuuudddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddd",
        ),
        (
            Box::new(VolatilityStop::new(3, 1.0)),
            "ud",
            "uuuuuddddduuuuuuuuuuuuuuuuuuuuuuuuuuuuuuuuuuuuuuuuuuuuuuddduuuuuuuuuuuuuuuuuudddddddddddddddduuuuuuuddddduuudddddduuddddddddddddddddddddddddduuuuddddd",
        ),
    ];
    for (mut study, symbols, expected) in cases {
        study.calculate(&bars);
        let colors = study.colors();
        let actual: String = (0..bars.len())
            .map(|bar| {
                study.plot_color(0, bar).map_or('-', |color| {
                    let band = colors.iter().position(|c| *c == color).unwrap();
                    symbols.as_bytes()[band] as char
                })
            })
            .collect();
        assert_eq!(actual, expected, "{}", study.name());
    }
    // Forty rising bars, then flat ones: from bar 69 the 30-bar range is zero.
    let flat: Vec<Bar> = (0..80)
        .map(|i| {
            let p = if i < 40 { 160.0 + i as f64 } else { 200.0 };
            Bar::new(chrono::DateTime::UNIX_EPOCH, p, p, p, p, 1.0)
        })
        .collect();
    let mut zone = ChopZone::default();
    zone.calculate(&flat);
    for bar in 69..80 {
        assert_eq!(zone.values().value(0, bar), Some(1.0), "bar {bar}");
        assert_eq!(zone.plot_color(0, bar), Some(zone.colors()[4]), "bar {bar}");
    }
}

/// Line `line` of a study value, `None` when the bar has no value or the line is NaN.
fn line_value(value: &IndicatorValue, line: usize) -> Option<f64> {
    match value {
        IndicatorValue::Single(v) if line == 0 => Some(*v),
        IndicatorValue::Multiple(vs) => vs.get(line).copied(),
        _ => None,
    }
    .filter(|v| !v.is_nan())
}

/// Each value is available on its own bar, even when no later bars have arrived yet.
#[test]
fn warm_ups_show_each_value_on_a_series_ending_at_its_bar() {
    let bars = fixture();
    type Case = (&'static str, fn() -> Box<dyn Indicator>);
    let studies: [Case; 5] = [
        ("MACD(12,26,9)", || Box::new(MACD::default())),
        ("Chop(14)", || Box::new(ChoppinessIndex::default())),
        ("Mass(9,25)", || {
            Box::new(MassIndex::new().with_periods(9, 25))
        }),
        ("SuperTrend(10,3)", || Box::new(SuperTrend::default())),
        ("SuperTrend(10,1)", || Box::new(SuperTrend::new(10, 1.0))),
    ];
    let mut failures = Vec::new();
    for (name, create) in studies {
        let mut checked_lines = 0;
        for row in EXPECTED.lines() {
            let mut tokens = row.split_whitespace();
            if tokens.next() != Some(name) {
                continue;
            }
            checked_lines += 1;
            let line = tokens.next().unwrap().parse().unwrap();
            let expected: Vec<_> = tokens.collect();
            assert_eq!(expected.len(), bars.len(), "{name}: one token per bar");
            for end in 1..=bars.len() {
                let mut study = create();
                study.calculate(&bars[..end]);
                let actual = line_value(&study.values().to_rows()[end - 1], line);
                let token = expected[end - 1];
                let want = (token != "-").then(|| token.parse::<f64>().unwrap());
                let equal = match (actual, want) {
                    (Some(a), Some(w)) => (a - w).abs() <= 1e-9 * w.abs() + 1e-12,
                    (a, w) => a == w,
                };
                if !equal {
                    failures.push(format!(
                        "{name} line {line}, prefix {end}: expected {want:?}, got {actual:?}"
                    ));
                }
            }
        }
        assert!(checked_lines > 0, "{name}: no expected lines");
    }
    assert!(failures.is_empty(), "\n{}", failures.join("\n"));
}

#[test]
fn staple_studies_match_published_definitions() {
    // Force Index needs three price changes to seed a period-three average.
    let short: Vec<_> = [1.0, 2.0, 4.0, 8.0]
        .into_iter()
        .map(|p| Bar::new(chrono::DateTime::UNIX_EPOCH, p, p, p, p, 1.0))
        .collect();
    for len in 0..=short.len() {
        let mut force = ForceIndex::new(3);
        force.calculate(&short[..len]);
        for i in 0..len {
            assert_eq!(
                force.values().value(0, i),
                if i < 3 { None } else { Some(7.0 / 3.0) },
                "Force Index seed, history length {len}, bar {i}"
            );
        }
    }
    let bars = fixture();
    let studies: Vec<(&str, Box<dyn Indicator>)> = vec![
        ("ZeroTrend(1)", Box::new(ZeroTrendVol::new(1))),
        ("ZeroTrend(20)", Box::new(ZeroTrendVol::new(20))),
        ("Parkinson(20)", Box::new(ParkinsonVol::default())),
        ("NetVolume", Box::new(NetVolume::default())),
        ("SMA(20)", Box::new(SMA::new(20))),
        ("EMA(12)", Box::new(EMA::new(12))),
        ("WMA(20)", Box::new(WMA::new(20))),
        ("RSI(14)", Box::new(RSI::new(14))),
        ("StochRSI(14,14,3,3)", Box::new(StochasticRSI::default())),
        ("MACD(12,26,9)", Box::new(MACD::default())),
        (
            "MACD(12,26,9,SMA,SMA)",
            Box::new(
                MACD::new(12, 26, 9)
                    .with_averages(OscillatorAverage::Simple, OscillatorAverage::Simple),
            ),
        ),
        (
            "MACD(12,26,9,SMA,EMA)",
            Box::new(
                MACD::new(12, 26, 9)
                    .with_averages(OscillatorAverage::Simple, OscillatorAverage::Exponential),
            ),
        ),
        ("BB(20,2)", Box::new(BollingerBands::default())),
        ("ATR(14)", Box::new(ATR::default())),
        (
            "ATR(14,SMA)",
            Box::new(ATR::new(14).with_smoothing(AtrSmoothing::Simple)),
        ),
        (
            "ATR(14,EMA)",
            Box::new(ATR::new(14).with_smoothing(AtrSmoothing::Exponential)),
        ),
        (
            "ATR(14,WMA)",
            Box::new(ATR::new(14).with_smoothing(AtrSmoothing::Weighted)),
        ),
        ("ADX(14)", Box::new(ADX::default())),
        ("DMI(14)", Box::new(DirectionalMovement::default())),
        (
            "DMI(14,20)",
            Box::new(DirectionalMovement::new(14).with_smoothing(20)),
        ),
        (
            "CSI(14,50,3000,25)",
            Box::new(
                CommoditySelectionIndex::new(14)
                    .with_point_value(50.0)
                    .with_margin(3000.0)
                    .with_commission(25.0),
            ),
        ),
        ("CCI(20)", Box::new(CCI::default())),
        ("MFI(14)", Box::new(MoneyFlowIndex::default())),
        ("Keltner(20,10,2)", Box::new(KeltnerChannels::default())),
        (
            "Keltner(20,10,2,SMA,HL2)",
            Box::new(
                KeltnerChannels::default()
                    .with_average(OscillatorAverage::Simple)
                    .with_source(crate::model::PriceSource::HL2),
            ),
        ),
        (
            "Keltner(20,10,2,TR)",
            Box::new(KeltnerChannels::default().with_band(KeltnerBand::TrueRange)),
        ),
        (
            "Keltner(20,10,2,Range)",
            Box::new(KeltnerChannels::default().with_band(KeltnerBand::Range)),
        ),
        ("LinReg(14)", Box::new(LinearRegression::default())),
        (
            "LinRegSlope(14)",
            Box::new(LinearRegressionSlope::default()),
        ),
        ("Aroon(14)", Box::new(Aroon::default())),
        ("HMA(20)", Box::new(HMA::new(20))),
        ("HMA(21)", Box::new(HMA::new(21))),
        ("VWMA(20)", Box::new(VWMA::default())),
        ("CMF(20)", Box::new(ChaikinMoneyFlow::default())),
        ("SuperTrend(10,3)", Box::new(SuperTrend::default())),
        ("SuperTrend(10,1)", Box::new(SuperTrend::new(10, 1.0))),
        ("PSAR(0.02,0.02,0.2)", Box::new(ParabolicSAR::default())),
        (
            "PSAR(0.01,0.03,0.12)",
            Box::new(ParabolicSAR::new(0.01, 0.03, 0.12)),
        ),
        ("ROC(14)", Box::new(RateOfChange::new(14))),
        ("StdDev(20)", Box::new(StandardDeviation::default())),
        ("Donchian(20)", Box::new(DonchianChannels::default())),
        (
            "Chandelier(22,14,3)",
            Box::new(ChandelierExit::new(22, 3.0).with_atr_period(14)),
        ),
        ("Stoch(14,3,3)", Box::new(Stochastic::default())),
        ("Stoch(14,1,3)", Box::new(Stochastic::new(14, 1, 3))),
        ("WilliamsR(14)", Box::new(WilliamsR::default())),
        ("BoP(14)", Box::new(BalanceOfPower::new(14))),
        ("BoP", Box::new(BalanceOfPower::default())),
        ("PPO(12,26,9)", Box::new(PriceOscillator::default())),
        (
            "PVO(12,26,9)",
            Box::new(PercentageVolumeOscillator::default()),
        ),
        ("OBV", Box::new(OnBalanceVolume::default())),
        ("A/D", Box::new(AccumulationDistribution::default())),
        ("AO(5,34)", Box::new(AwesomeOscillator::default())),
        ("UO(7,14,28)", Box::new(UltimateOscillator::default())),
        ("TP", Box::new(TypicalPrice::default())),
        ("WC", Box::new(WeightedClose::default())),
        ("MP", Box::new(MedianPrice::default())),
        ("OHLC4", Box::new(OHLC4::default())),
        ("HLC3", Box::new(HLC3::default())),
        ("HL2", Box::new(HL2::default())),
        ("TR", Box::new(TrueRange::default())),
        ("Force(13)", Box::new(ForceIndex::default())),
        ("ElderRay(13)", Box::new(ElderRay::default())),
        ("Vortex(14)", Box::new(VortexIndicator::default())),
        ("Chop(14)", Box::new(ChoppinessIndex::default())),
        ("TRIX(15,9)", Box::new(TRIX::new(15))),
        ("Mass(9,25)", Box::new(MassIndex::new().with_periods(9, 25))),
        ("%B(20,2)", Box::new(PercentB::default())),
        ("BBW(20,2)", Box::new(BollingerBandsWidth::default())),
        (
            "Env(20,2.5,SMA)",
            Box::new(Envelopes::new(20, 2.5, EnvelopeAverage::Simple)),
        ),
        (
            "Env(20,2.5,EMA)",
            Box::new(Envelopes::new(20, 2.5, EnvelopeAverage::Exponential)),
        ),
        (
            "MAChannel(20,10,3,-2)",
            Box::new(MAChannel::new(20, 10).with_offsets(3, -2)),
        ),
        ("CV(10,10)", Box::new(ChaikinVolatility::default())),
        ("CMO(14)", Box::new(ChandeMomentumOscillator::new(14))),
        ("MD(14)", Box::new(McGinleyDynamic::new(14))),
        ("Coppock(14,11,10)", Box::new(CoppockCurve::default())),
        ("Ichimoku(9,26,52)", Box::new(IchimokuCloud::default())),
        ("Alligator(13,8,5)", Box::new(WilliamsAlligator::default())),
        ("ChandeKroll(10,1,9)", Box::new(ChandeKrollStop::default())),
        ("Median(3,14,2)", Box::new(Median::default())),
        ("Median(4,14,2)", Box::new(Median::new(4, 14, 2.0))),
        ("VStop(20,2)", Box::new(VolatilityStop::default())),
        ("VStop(3,1)", Box::new(VolatilityStop::new(3, 1.0))),
        ("ChopZone", Box::new(ChopZone::default())),
        ("BollingerBars", Box::new(BollingerBars::default())),
        (
            "Ichimoku(9,26,52,22)",
            Box::new(IchimokuCloud::new(9, 26, 52).with_displacement(22)),
        ),
        ("AC(5,34,5)", Box::new(AcceleratorOscillator::default())),
        ("AroonOsc(14)", Box::new(AroonOscillator::default())),
        ("ADR(14)", Box::new(AverageDailyRange::default())),
        ("BBTrend(20,50,2)", Box::new(BBTrend::default())),
        ("ChaikinOsc(3,10)", Box::new(ChaikinOscillator::default())),
        ("KVO(34,55,13)", Box::new(KlingerOscillator::default())),
        ("BBP(13)", Box::new(BullBearPower::default())),
        (
            "ADRatioBars(9)",
            Box::new(AdvanceDeclineRatioBars::default()),
        ),
        ("Ulcer(14)", Box::new(UlcerIndex::default())),
        ("DPO(21)", Box::new(DetrendedPriceOscillator::default())),
        (
            "DPO(21,centered)",
            Box::new(DetrendedPriceOscillator::new(21).with_centered(true)),
        ),
        (
            "PMO(35,20,10)",
            Box::new(PriceMomentumOscillator::default()),
        ),
        ("RCIRibbon(10,30,50)", Box::new(RciRibbon::default())),
        ("RVI(10)", Box::new(RelativeVolatilityIndex::default())),
        ("SMIEI(20,5,5)", Box::new(SMIErgodicIndicator::default())),
        ("SMIEO(20,5,5)", Box::new(SMIErgodicOscillator::default())),
        ("Woodies(6,14)", Box::new(WoodiesCCI::default())),
        ("Woodies(6,14,hlc3)", {
            let mut study = crate::studies::ConfiguredStudy::new(Box::new(WoodiesCCI::default()));
            study
                .set_input(
                    "source",
                    crate::studies::InputValue::Source(crate::studies::StudySource::Price(
                        crate::model::PriceSource::HLC3,
                    )),
                )
                .unwrap();
            Box::new(study)
        }),
        ("Fractals(2)", Box::new(WilliamsFractals::default())),
        ("Fractals(3)", Box::new(WilliamsFractals::new(3))),
        (
            "PivotsHL(10,10,10,10)",
            Box::new(PivotPointsHighLow::default()),
        ),
        (
            "PivotsHL(3,2,4,1)",
            Box::new(PivotPointsHighLow::new(3, 2, 4, 1)),
        ),
        ("Gaps(15,30)", Box::new(Gaps::default())),
        (
            "Gaps(3,10,partial,12)",
            Box::new(
                Gaps::new(3, 10.0)
                    .with_partial_closing(true)
                    .with_trail_limit(Some(12)),
            ),
        ),
        ("RSIDiv(14,5,5,5,60)", Box::new(RsiDivergence::default())),
        (
            "RSIDiv(14,3,2,2,40,hidden)",
            Box::new(RsiDivergence::new(14, 3, 2, 2, 40).with_divergences(true, true, true, true)),
        ),
    ];
    let mut studies: Vec<_> = studies
        .into_iter()
        .map(|(name, study)| (name, study, bars.clone()))
        .collect();
    // The boundary is inclusive; extrema expire one second later, even across gaps.
    let calendar: Vec<_> = [
        (0, 100.0, 0.0, 50.0),
        (86_400, 80.0, 10.0, 40.0),
        (363 * 86_400, 60.0, 20.0, 40.0),
        (364 * 86_400 - 1, 55.0, 25.0, 40.0),
        (364 * 86_400, 50.0, 30.0, 40.0),
        (364 * 86_400 + 1, 45.0, 35.0, 40.0),
        (365 * 86_400 + 1, 40.0, 32.0, 36.0),
        (800 * 86_400, 30.0, 26.0, 28.0),
    ]
    .into_iter()
    .map(|(t, high, low, close)| {
        Bar::new(
            Utc.timestamp_opt(t, 0).unwrap(),
            close,
            high,
            low,
            close,
            1.0,
        )
    })
    .collect();
    let minutes: Vec<_> = (0..300)
        .map(|i| {
            Bar::new(
                Utc.timestamp_opt(i * 60, 0).unwrap(),
                2.0,
                10.0,
                0.0,
                2.0,
                1.0,
            )
        })
        .collect();
    let weekly: Vec<_> = [0, 7, 357, 364, 371, 735]
        .into_iter()
        .enumerate()
        .map(|(i, day)| {
            let high = 100.0 - i as f64 * 10.0;
            Bar::new(
                Utc.timestamp_opt(day * 86_400, 0).unwrap(),
                20.0,
                high,
                0.0,
                20.0,
                1.0,
            )
        })
        .collect();
    let flat: Vec<_> = calendar
        .iter()
        .map(|b| Bar::new(b.time, 10.0, 10.0, 10.0, 10.0, 1.0))
        .collect();
    // With period 2, each EMA seeds with two existing inputs, alpha = 2/3.
    let short: Vec<_> = [2.0, 4.0, 8.0, 6.0, 10.0, 5.0]
        .into_iter()
        .enumerate()
        .map(|(i, c)| Bar::new(bars[i].time, c, c, c, c, 1.0))
        .collect();
    let constant = vec![Bar::new(bars[0].time, 100.0, 100.0, 100.0, 100.0, 1.0); 60];
    // RSI(2) starts at bar 2; stochastic(2) at 3, K(2) at 4, D(2) at 5.
    let rsi_short: Vec<_> = [1.0, 2.0, 1.0, 2.0, 1.0, 3.0, 2.0, 4.0]
        .into_iter()
        .enumerate()
        .map(|(i, c)| Bar::new(bars[i].time, c, c, c, c, 1.0))
        .collect();
    // RSI(2) is 50, 250/3 and 62.5 on bars 2 to 4, and 62.5 over the equal closes after. The
    // stochastic(3) is 0.375 on bar 4 and 0 on bar 5; from bar 6 the RSI window has no range and
    // keeps 0.
    let rsi_flat: Vec<_> = [1.0, 2.0, 1.0, 3.0, 2.5, 2.5, 2.5, 2.5, 2.5, 2.5]
        .into_iter()
        .enumerate()
        .map(|(i, c)| Bar::new(bars[i].time, c, c, c, c, 1.0))
        .collect();
    // Without a loss the RSI stays at 100, so no stochastic window has a range.
    let rising: Vec<_> = (1..=60)
        .map(f64::from)
        .zip(&bars)
        .map(|(c, b)| Bar::new(b.time, c, c, c, c, 1.0))
        .collect();
    let doubling: Vec<_> = [1.0, 2.0, 4.0, 2.0, 4.0, 8.0]
        .into_iter()
        .enumerate()
        .map(|(i, c)| Bar::new(bars[i].time, c, c, c, c, 1.0))
        .collect();
    let vigor: Vec<_> = [1.0, 2.0, 3.0, 4.0, 1.0, 2.0, 3.0, 4.0]
        .into_iter()
        .enumerate()
        .map(|(i, c)| Bar::new(bars[i].time, 0.0, 10.0, 0.0, c, 1.0))
        .collect();
    let ties: Vec<_> = [1.0, 1.0, 2.0, 2.0]
        .into_iter()
        .enumerate()
        .map(|(i, c)| Bar::new(bars[i].time, c, c, c, c, 1.0))
        .collect();
    // 1000 closes in eighths of a tick: a 600-bar triangle wave with a ripple, long enough for every
    // Special K component and both signal smoothings.
    let long: Vec<_> = (0..1000_i64)
        .map(|i| {
            let c = (1600 + 2 * (i % 600 - 300).abs() + (i * 37) % 29) as f64 / 4.0;
            Bar::new(
                Utc.timestamp_opt(1_700_000_000 + i * 60, 0).unwrap(),
                c,
                c,
                c,
                c,
                1.0,
            )
        })
        .collect();
    // Bars of the given highs, lows and closes, each opening at its close.
    let hand = |rows: Vec<(f64, f64, f64)>| -> Vec<Bar> {
        rows.into_iter()
            .enumerate()
            .map(|(i, (h, l, c))| {
                Bar::new(
                    bars[0].time + chrono::Duration::minutes(i as i64),
                    c,
                    h,
                    l,
                    c,
                    1.0,
                )
            })
            .collect()
    };
    // Range-2 bars: an up gap filled in two steps, a gap too small, an up gap closed by a down
    // gap's bar, a down gap entered part way, and two later down gaps.
    let gap_bars = hand(
        [100.0; 14]
            .into_iter()
            .chain([
                103.0, 104.0, 104.0, 103.5, 102.75, 103.0, 102.5, 105.0, 108.0, 108.0, 104.0,
                104.0, 105.5, 104.0, 100.5, 100.0, 96.0,
            ])
            .chain([95.0; 9])
            .map(|m| (m + 1.0, m - 1.0, m))
            .collect(),
    );
    // Flat tops of two, five and six equal highs, and the same bottoms one lower.
    let tie_bars = hand(
        [
            1, 2, 5, 5, 3, 2, 1, 4, 4, 4, 4, 4, 4, 3, 2, 1, 4, 4, 4, 4, 4, 3, 2, 3, 3, 4, 5,
        ]
        .into_iter()
        .map(|h| (h as f64, h as f64 - 1.0, h as f64 - 0.5))
        .collect(),
    );
    // Closes in legs of (step, bars): a regular bullish and a regular bearish divergence.
    let legs = [
        (1.0, 20),
        (-3.0, 8),
        (2.0, 8),
        (-1.0, 18),
        (3.0, 10),
        (1.0, 8),
        (-2.0, 6),
        (1.0, 6),
        (0.75, 12),
        (-1.0, 6),
        (-3.0, 6),
        (2.0, 6),
        (-1.0, 13),
        (2.0, 8),
    ];
    let mut closes = vec![100.0];
    for (step, count) in legs {
        for _ in 0..count {
            closes.push(closes[closes.len() - 1] + step);
        }
    }
    let divergence_bars = hand(closes.iter().map(|c| (c + 1.0, c - 1.0, *c)).collect());
    // The same divergences at prices a trillion times smaller: the RSI does not depend on scale.
    let tiny_divergence_bars = hand(
        closes
            .iter()
            .map(|c| ((c + 1.0) * 1e-12, (c - 1.0) * 1e-12, c * 1e-12))
            .collect(),
    );
    use crate::studies::{AverageLine, AverageType, MACombination};
    let combination_bars: Vec<_> = [2.0, 4.0, 8.0, 6.0, 10.0, 5.0]
        .into_iter()
        .enumerate()
        .map(|(i, c)| {
            Bar::new(
                bars[i].time,
                c - 1.0,
                c + 1.0,
                c - 1.0,
                c,
                if i % 2 == 0 { 1.0 } else { 2.0 },
            )
        })
        .collect();
    let combo = |types: &[(AverageType, usize, crate::model::PriceSource)]| -> Box<dyn Indicator> {
        Box::new(
            MACombination::new(
                types
                    .iter()
                    .map(|&(kind, period, source)| {
                        AverageLine::new(kind, period, egui::Color32::BLUE).with_source(source)
                    })
                    .collect(),
            )
            .unwrap(),
        )
    };
    studies.extend([
        (
            "MA-combination-a",
            combo(&[
                (AverageType::Simple, 2, crate::model::PriceSource::Close),
                (
                    AverageType::Exponential,
                    2,
                    crate::model::PriceSource::Close,
                ),
                (AverageType::Weighted, 2, crate::model::PriceSource::Close),
            ]),
            combination_bars.clone(),
        ),
        (
            "MA-combination-b",
            combo(&[
                (AverageType::Smoothed, 2, crate::model::PriceSource::Close),
                (
                    AverageType::VolumeWeighted,
                    2,
                    crate::model::PriceSource::Close,
                ),
                (AverageType::Hull, 4, crate::model::PriceSource::Open),
            ]),
            combination_bars,
        ),
        (
            "LinRegChannel-hand",
            Box::new(crate::studies::LinearRegressionChannel::new(3, 2.0)) as Box<dyn Indicator>,
            {
                let mut series = ties.clone();
                for (bar, c) in series.iter_mut().zip([1.0, 4.0, 2.0, 4.0]) {
                    bar.close = c;
                }
                series
            },
        ),
        (
            "LinRegChannel-asym-hand",
            Box::new(
                crate::studies::LinearRegressionChannel::new(3, 2.0).with_multipliers(2.0, 1.0),
            ) as Box<dyn Indicator>,
            {
                let mut series = ties.clone();
                for (bar, c) in series.iter_mut().zip([1.0, 4.0, 2.0, 4.0]) {
                    bar.close = c;
                }
                series
            },
        ),
        (
            "LinRegChannel-extreme-hand",
            Box::new(
                crate::studies::LinearRegressionChannel::new(3, 2.0)
                    .with_multipliers(2.0, 1.0)
                    .with_deviations_used(false, true),
            ) as Box<dyn Indicator>,
            hand(vec![
                (f64::NAN, f64::NAN, f64::NAN),
                (3.0, 1.0, 2.0),
                (5.0, 3.0, 4.0),
                (f64::NAN, 2.0, 3.0),
            ]),
        ),
        (
            "LinRegChannel-extreme-ties-hand",
            Box::new(
                crate::studies::LinearRegressionChannel::new(4, 2.0)
                    .with_deviations_used(false, false),
            ) as Box<dyn Indicator>,
            ties.clone(),
        ),
        (
            "KST-hand",
            Box::new(KnowSureThing::new().with_params([1; 4], [2; 4], 2)) as Box<dyn Indicator>,
            doubling,
        ),
        ("RVI-hand", Box::new(RelativeVigorIndex::new(2)), vigor),
        (
            "Rank-flat-hand",
            Box::new(RankCorrelationIndex::new(4)),
            flat[..5].to_vec(),
        ),
        (
            "Rank-ties-hand",
            Box::new(RankCorrelationIndex::new(4)),
            [5.0, 1.0, 1.0, 2.0, 2.0]
                .into_iter()
                .enumerate()
                .map(|(i, c)| Bar::new(bars[i].time, c, c, c, c, 1.0))
                .collect(),
        ),
        (
            "StochRSI-hand",
            Box::new(StochasticRSI::new(2, 2, 2, 2)) as Box<dyn Indicator>,
            rsi_short[..6].to_vec(),
        ),
        (
            "StochRSI-flat-hand",
            Box::new(StochasticRSI::new(2, 3, 2, 2)),
            rsi_flat,
        ),
        (
            "StochRSI-rising",
            Box::new(StochasticRSI::default()),
            rising,
        ),
        (
            "StochRSI@31",
            Box::new(StochasticRSI::default()),
            bars[..31].to_vec(),
        ),
        (
            "StochRSI@32",
            Box::new(StochasticRSI::default()),
            bars[..32].to_vec(),
        ),
        (
            "StochRSI@33",
            Box::new(StochasticRSI::default()),
            bars[..33].to_vec(),
        ),
        (
            "DEMA(2)-hand",
            Box::new(DEMA::new(2)) as Box<dyn Indicator>,
            short.clone(),
        ),
        ("TEMA(2)-hand", Box::new(TEMA::new(2)), short),
        (
            "DEMA(20)-constant",
            Box::new(DEMA::new(20)),
            constant.clone(),
        ),
        ("TEMA(20)-constant", Box::new(TEMA::new(20)), constant),
        (
            "52W-levels-calendar",
            Box::new({
                let mut study = Week52HighLowLevels::default();
                study
                    .set_input("high_source", crate::studies::InputValue::Choice(1))
                    .unwrap();
                study
                    .set_input("low_source", crate::studies::InputValue::Choice(1))
                    .unwrap();
                study
            }) as Box<dyn Indicator>,
            calendar.clone(),
        ),
        (
            "52W-levels-weekly",
            Box::new({
                let mut study = Week52HighLowLevels::default();
                study
                    .set_input("high_source", crate::studies::InputValue::Choice(1))
                    .unwrap();
                study
                    .set_input("low_source", crate::studies::InputValue::Choice(1))
                    .unwrap();
                study
            }),
            weekly.clone(),
        ),
        ("52W%-flat", Box::new(Week52HighLow::default()), flat),
        (
            "52W%-calendar",
            Box::new(Week52HighLow::default()),
            calendar,
        ),
        ("52W%-minutes", Box::new(Week52HighLow::default()), minutes),
        ("52W%-weekly", Box::new(Week52HighLow::default()), weekly),
        (
            "SpecialK-long",
            Box::new(PringsSpecialK::default()) as Box<dyn Indicator>,
            long,
        ),
        ("Gaps-hand", Box::new(Gaps::default()), gap_bars.clone()),
        (
            "Gaps-hand-partial",
            Box::new(Gaps::default().with_partial_closing(true)),
            gap_bars.clone(),
        ),
        (
            "Gaps-hand(3,partial,6)",
            Box::new(
                Gaps::new(3, 30.0)
                    .with_partial_closing(true)
                    .with_trail_limit(Some(6)),
            ),
            gap_bars,
        ),
        (
            "Fractals-ties",
            Box::new(WilliamsFractals::default()),
            tie_bars.clone(),
        ),
        (
            "PivotsHL-ties",
            Box::new(PivotPointsHighLow::new(2, 2, 2, 2)),
            tie_bars,
        ),
        (
            "RSIDiv-hand",
            Box::new(RsiDivergence::default()),
            divergence_bars.clone(),
        ),
        (
            "RSIDiv-hand-tiny",
            Box::new(RsiDivergence::default()),
            tiny_divergence_bars,
        ),
        // 18 bars lie between the bullish pivots and 23 between the bearish ones.
        (
            "RSIDiv(14,5,5,5,18)-hand",
            Box::new(RsiDivergence::new(14, 5, 5, 5, 18)),
            divergence_bars,
        ),
    ]);
    use crate::studies::{
        AutoAnchor, PivotMethod, PivotPoints, PivotTimeframe, TimeWeightedAvgPrice,
        VwapAutoAnchored,
    };
    // The fixture's minute bars cross UTC midnight once, before bar 107.
    for (name, method) in [
        ("Pivots-Trad", PivotMethod::Traditional),
        ("Pivots-Fib", PivotMethod::Fibonacci),
        ("Pivots-Woodie", PivotMethod::Woodie),
        ("Pivots-Classic", PivotMethod::Classic),
        ("Pivots-DM", PivotMethod::DM),
        ("Pivots-Cam", PivotMethod::Camarilla),
    ] {
        studies.push((
            name,
            Box::new(PivotPoints::new().with_method(method)),
            bars.clone(),
        ));
    }
    // The fixture as daily bars, 14 November 2023 to 11 April 2024.
    let daily: Vec<_> = bars
        .iter()
        .enumerate()
        .map(|(i, b)| Bar {
            time: Utc
                .timestamp_opt(1_700_000_000 + i as i64 * 86_400, 0)
                .unwrap(),
            ..b.clone()
        })
        .collect();
    let mut monthly = PivotPoints::new().with_method(PivotMethod::Woodie);
    monthly.set_timeframe(crate::model::Timeframe::Day1);
    // Length 20 with all three band pairs, as the rows were first computed.
    let auto = |anchor| {
        let mut study = VwapAutoAnchored::new().with_anchor(anchor).with_length(20);
        for pair in ["show_band_2", "show_band_3"] {
            study
                .set_input(pair, crate::studies::InputValue::Toggle(true))
                .unwrap();
        }
        study
    };
    let mut auto_percent = auto(AutoAnchor::Auto);
    for (id, value) in [
        ("percentage_bands", crate::studies::InputValue::Toggle(true)),
        ("band_multiplier", crate::studies::InputValue::Number(1.5)),
        ("band_multiplier_2", crate::studies::InputValue::Number(3.0)),
        ("band_multiplier_3", crate::studies::InputValue::Number(4.5)),
    ] {
        auto_percent.set_input(id, value).unwrap();
    }
    studies.extend([
        (
            "Pivots-Woodie-auto-daily",
            Box::new(monthly) as Box<dyn Indicator>,
            daily.clone(),
        ),
        (
            "Pivots-Trad-weekly-daily",
            Box::new(PivotPoints::new().with_timeframe(PivotTimeframe::Weekly)),
            daily.clone(),
        ),
        (
            "Pivots-DM-monthly-back2",
            Box::new(
                PivotPoints::new()
                    .with_method(PivotMethod::DM)
                    .with_timeframe(PivotTimeframe::Monthly)
                    .with_pivots_back(2),
            ),
            daily,
        ),
        (
            "TWAP",
            Box::new(TimeWeightedAvgPrice::default()),
            bars.clone(),
        ),
        ("AutoVWAP", Box::new(auto(AutoAnchor::Auto)), bars.clone()),
        (
            "AutoVWAP-HH",
            Box::new(auto(AutoAnchor::HighestHigh)),
            bars.clone(),
        ),
        (
            "AutoVWAP-LL",
            Box::new(auto(AutoAnchor::LowestLow)),
            bars.clone(),
        ),
        (
            "AutoVWAP-HV",
            Box::new(auto(AutoAnchor::HighestVolume)),
            bars.clone(),
        ),
        // Bands at 1.5, 3 and 4.5 percent of the VWAP.
        ("AutoVWAP-pct", Box::new(auto_percent), bars.clone()),
    ]);
    let available = |name: &str| match name {
        "RVOL-chicago" | "Sessions-default" => cfg!(feature = "timezones"),
        "Sessions-fixed" => !cfg!(feature = "timezones"),
        _ => true,
    };
    studies.extend(time_studies(&bars));
    studies.retain(|(name, _, _)| available(name));
    for (name, study, data) in &mut studies {
        study.calculate(data);
        if name.starts_with("RVOL-") || name.starts_with("PSAR") {
            let line = |study: &dyn Indicator| {
                (0..study.values().len())
                    .map(|at| study.plot_value(0, at))
                    .collect::<Vec<_>>()
            };
            let expected = line(study.as_ref());
            let mut incremental = study.clone_box();
            incremental.calculate(&[]);
            for end in 1..=data.len() {
                incremental.update(&data[..end], end - 1);
                assert_eq!(line(incremental.as_ref()), expected[..end], "{name} {end}");
                let mut corrected = data[..end].to_vec();
                // A wider bar can turn the SAR; relative volume reads the doubled volume.
                corrected[end - 1].volume *= 2.0;
                corrected[end - 1].high += 1.0;
                corrected[end - 1].low -= 1.0;
                incremental.update(&corrected, end - 1);
                let mut fresh = study.clone_box();
                fresh.calculate(&corrected);
                assert_eq!(
                    line(incremental.as_ref()),
                    line(fresh.as_ref()),
                    "{name} correction {end}"
                );
                incremental.update(&data[..end], end - 1);
                assert_eq!(
                    line(incremental.as_ref()),
                    expected[..end],
                    "{name} restore {end}"
                );
            }
        }
    }

    let mut failures = Vec::new();
    let mut checked_lines = vec![0; studies.len()];
    let mut gap_rows = std::collections::BTreeMap::<usize, Vec<(usize, Vec<&str>)>>::new();
    for row in EXPECTED.lines() {
        let mut tokens = row.split_whitespace();
        let name = tokens.next().unwrap();
        if !available(name) {
            continue;
        }
        let line: usize = tokens.next().unwrap().parse().unwrap();
        let idx = studies.iter().position(|(n, _, _)| *n == name);
        let idx = idx.unwrap_or_else(|| panic!("{name} has expected values but is not built"));
        checked_lines[idx] += 1;
        if name.starts_with("Gaps") {
            gap_rows
                .entry(idx)
                .or_default()
                .push((line, tokens.collect()));
            continue;
        }
        let values = studies[idx].1.values().to_rows();
        assert_eq!(
            values.len(),
            studies[idx].2.len(),
            "{name}: one value per bar"
        );
        let expected: Vec<&str> = tokens.collect();
        assert_eq!(
            expected.len(),
            values.len(),
            "{name} line {line}: one token per bar"
        );
        let mismatches: Vec<String> = expected
            .iter()
            .zip(values)
            .enumerate()
            .filter_map(|(bar, (token, value))| {
                let actual = line_value(&value, line);
                let want = (*token != "-").then(|| token.parse::<f64>().unwrap());
                let ok = match (want, actual) {
                    (None, None) => true,
                    (Some(w), Some(a)) => (a - w).abs() <= 1e-9 * w.abs() + 1e-12,
                    _ => false,
                };
                (!ok).then(|| format!("bar {bar}: expected {want:?}, got {actual:?}"))
            })
            .collect();
        if let Some(first) = mismatches.first() {
            failures.push(format!(
                "{name} line {line}: {} bars differ, first {first}",
                mismatches.len()
            ));
        }
    }
    // Gap rows hold gap `j`'s near and far edge on each bar it covers in lines `2 * (j % max)` and
    // `2 * (j % max) + 1`. Each run of bars with one extent is a zone; a zone after a partial fill
    // starts on the last bar of the one before.
    for (idx, mut rows) in gap_rows {
        rows.sort_by_key(|(line, _)| *line);
        let mut expected = Vec::new();
        for pair in rows.chunks(2) {
            let (near, far) = (&pair[0].1, &pair[1].1);
            let (mut previous, mut start) = (None, 0);
            for bar in 0..=near.len() {
                let current = near.get(bar).filter(|token| **token != "-").map(|token| {
                    (
                        token.parse::<f64>().unwrap(),
                        far[bar].parse::<f64>().unwrap(),
                    )
                });
                if current == previous {
                    continue;
                }
                if let Some((near, far)) = previous {
                    expected.push(crate::studies::StudyZone {
                        bars: start..bar,
                        top: near.max(far),
                        bottom: near.min(far),
                        plot: usize::from(near < far),
                    });
                }
                start = if previous.is_some() { bar - 1 } else { bar };
                previous = current;
            }
        }
        let mut actual = studies[idx].1.zones().to_vec();
        for zones in [&mut expected, &mut actual] {
            zones.sort_by_key(|zone| (zone.bars.start, zone.bars.end));
        }
        if actual != expected {
            failures.push(format!(
                "{}: expected zones {expected:?}, got {actual:?}",
                studies[idx].0
            ));
        }
    }
    for ((name, _, _), lines) in studies.iter().zip(&checked_lines) {
        assert!(*lines > 0, "{name} is built but has no expected values");
    }
    assert!(failures.is_empty(), "\n{}", failures.join("\n"));
}

/// The calendar-time studies, each with the series its rows were computed on.
fn time_studies(bars: &[Bar]) -> Vec<(&'static str, Box<dyn Indicator>, Vec<Bar>)> {
    use crate::model::{BarClock, Instrument, Session, SessionWindow, Timeframe, TimezoneId};
    use crate::studies::{
        RelativeVolumeAnchor, RelativeVolumeAtTime, RelativeVolumeMode, Seasonality,
        TradingSessions, Volume24h,
    };
    use chrono::{NaiveTime, Weekday};
    let series = |points: &[(i64, f64, f64)]| -> Vec<Bar> {
        points
            .iter()
            .map(|&(t, c, v)| Bar::new(Utc.timestamp_opt(t, 0).unwrap(), c, c, c, c, v))
            .collect()
    };
    let volumes = |points: &[(i64, f64)]| -> Vec<Bar> {
        series(&points.iter().map(|&(t, v)| (t, 1.0, v)).collect::<Vec<_>>())
    };
    let clock = |mut study: Box<dyn Indicator>, timeframe| {
        study.set_bar_clock(&BarClock::new(timeframe));
        study
    };
    let hour = |h| NaiveTime::from_hms_opt(h, 0, 0).unwrap();
    // 2024-03-04 is a Monday; the second day lacks 01:00 and the third starts at 01:00.
    let utc_days = volumes(
        &[
            (0, 100.0),
            (1, 50.0),
            (2, 150.0),
            (24, 120.0),
            (26, 60.0),
            (49, 80.0),
            (50, 40.0),
            (72, 300.0),
            (73, 100.0),
            (74, 200.0),
            (75, 100.0),
        ]
        .map(|(h, v)| (1_709_510_400 + h * 3_600, v)),
    );
    // Chicago 17:00 on 7, 8 and 10 March 2024 and the next mornings; clocks moved on the 10th.
    let chicago = volumes(&[
        (1_709_852_400, 100.0),
        (1_709_856_000, 100.0),
        (1_709_910_000, 200.0),
        (1_710_108_000, 300.0),
        (1_710_111_600, 100.0),
        (1_710_162_000, 400.0),
    ]);
    let futures = Instrument::new("FUTURES")
        .with_time_zone(TimezoneId::named("America/Chicago").unwrap_or_default())
        .with_session(Session::new([SessionWindow::new(
            [
                Weekday::Mon,
                Weekday::Tue,
                Weekday::Wed,
                Weekday::Thu,
                Weekday::Fri,
            ],
            hour(17),
            hour(16),
        )]));
    let mut overnight = RelativeVolumeAtTime::new(1);
    overnight.set_instrument(Some(&futures));
    // Daily bars from Monday 1 January 2024; Monday the 8th and Thursday the 11th are missing.
    let daily = volumes(
        &[
            (1, 100.0),
            (2, 100.0),
            (3, 100.0),
            (4, 100.0),
            (5, 100.0),
            (9, 150.0),
            (10, 150.0),
            (12, 300.0),
        ]
        .map(|(d, v)| (1_704_067_200 + (d - 1) * 86_400, v)),
    );
    let seasons = series(
        &[
            ((2021, 12, 15), 100.0),
            ((2022, 1, 10), 104.0),
            ((2022, 1, 25), 110.0),
            ((2022, 2, 14), 99.0),
            ((2022, 12, 20), 120.0),
            ((2023, 1, 5), 118.0),
            ((2023, 1, 30), 126.0),
            ((2023, 2, 10), 130.0),
            ((2023, 2, 27), 132.0),
            ((2024, 1, 15), 140.0),
            ((2024, 2, 15), 150.0),
        ]
        .map(|((y, m, d), c)| {
            (
                Utc.with_ymd_and_hms(y, m, d, 0, 0, 0).unwrap().timestamp(),
                c,
                1.0,
            )
        }),
    );
    // Session edges in January, after the United States moved its clocks in March but before
    // the United Kingdom did, and in British summer time.
    let sessions = volumes(
        &[
            1_705_269_540,
            1_705_269_600,
            1_705_276_800,
            1_705_298_340,
            1_705_298_400,
            1_705_307_400,
            1_705_327_200,
            1_705_329_000,
            1_705_336_140,
            1_705_336_200,
            1_710_163_800,
            1_710_187_140,
            1_710_187_200,
            1_719_819_000,
        ]
        .map(|t| (t, 1.0)),
    );
    let hourly = volumes(
        &[
            (0, 10.0),
            (1, 20.0),
            (5, 30.0),
            (23, 40.0),
            (24, 50.0),
            (25, 60.0),
            (49, 70.0),
            (72, 80.0),
            (96, 90.0),
        ]
        .map(|(h, v)| (h * 3_600, v)),
    );
    vec![
        ("Volume24h", Box::new(Volume24h::new()), bars.to_vec()),
        ("Volume24h-hand", Box::new(Volume24h::new()), hourly.clone()),
        (
            "Volume24h-weekly",
            clock(Box::<Volume24h>::default(), Timeframe::Week1),
            hourly[..4].to_vec(),
        ),
        (
            "RVOL-cumulative",
            Box::new(RelativeVolumeAtTime::new(2)),
            utc_days.clone(),
        ),
        (
            "RVOL-regular",
            Box::new(RelativeVolumeAtTime::new(2).with_mode(RelativeVolumeMode::Regular)),
            utc_days,
        ),
        ("RVOL-chicago", Box::new(overnight), chicago),
        (
            "RVOL-week-daily",
            clock(
                Box::new(RelativeVolumeAtTime::new(1).with_anchor(RelativeVolumeAnchor::Week)),
                Timeframe::Day1,
            ),
            daily,
        ),
        (
            "RVOL-4h",
            clock(
                Box::new(RelativeVolumeAtTime::new(1).with_anchor_interval(Some(Timeframe::Hour4))),
                Timeframe::Hour1,
            ),
            volumes(
                &[
                    (0, 10.0),
                    (1, 20.0),
                    (2, 30.0),
                    (3, 40.0),
                    (4, 20.0),
                    (5, 10.0),
                    (6, 30.0),
                    (7, 140.0),
                ]
                .map(|(h, v)| (h * 3600, v)),
            ),
        ),
        (
            "RVOL-36h",
            clock(
                Box::new(RelativeVolumeAtTime::new(1).with_anchor_interval(Some(
                    Timeframe::Custom(std::num::NonZeroU64::new(129_600).unwrap()),
                ))),
                Timeframe::Hour1,
            ),
            volumes(
                &(0..38)
                    .map(|h| (h * 3600, if h == 36 { 2.0 } else { 1.0 }))
                    .collect::<Vec<_>>(),
            ),
        ),
        (
            "RVOL-bars",
            clock(
                Box::new(RelativeVolumeAtTime::new(2).with_anchor_interval(Some(
                    Timeframe::Custom(std::num::NonZeroU64::new(2400).unwrap()),
                ))),
                Timeframe::Hour1,
            ),
            volumes(&[(0, 10.0), (1, 20.0), (2, 30.0), (3, 60.0)].map(|(h, v)| (h * 3600, v))),
        ),
        (
            "Seasonality-hand",
            Box::new(Seasonality::new()),
            seasons.clone(),
        ),
        (
            "Seasonality-2023",
            Box::new(Seasonality::new().with_start_year(2023)),
            seasons,
        ),
        (
            if cfg!(feature = "timezones") {
                "Sessions-default"
            } else {
                "Sessions-fixed"
            },
            Box::new(TradingSessions::new()),
            sessions.clone(),
        ),
        (
            "Sessions-overnight",
            Box::new(TradingSessions::new().with_session(
                0,
                "Overnight",
                hour(22),
                hour(6),
                TimezoneId::utc(),
            )),
            sessions,
        ),
    ]
}

/// A refit drops the expired bar and replaces all three lines on an append or correction, with
/// each band a deviation away or through its extreme high or low, whichever its switch selects.
#[test]
fn regression_channel_refits_the_last_n_bars_on_update() {
    use crate::studies::LinearRegressionChannel;
    // Each bar's high and low lie these distances above and below its close.
    let spread = [(1.0, 0.5), (0.0, 1.0), (0.5, 0.0), (2.0, 3.0)];
    let initial: Vec<_> = [1.0, 2.0, 4.0, 2.0]
        .into_iter()
        .zip(spread)
        .enumerate()
        .map(|(i, (c, (up, down)))| {
            Bar::new(
                Utc.timestamp_opt(i as i64, 0).unwrap(),
                c,
                c + up,
                c - down,
                c,
                1.0,
            )
        })
        .collect();
    let mut study = LinearRegressionChannel::new(3, 2.0);
    let mut bars = initial.clone();
    for (use_upper, use_lower) in [(true, true), (false, true), (true, false), (false, false)] {
        bars.clone_from(&initial);
        study = study.with_deviations_used(use_upper, use_lower);
        assert!(
            study.is_incremental(),
            "the trailing channel must refit on every live update"
        );
        study.calculate(&bars[..2]);
        assert!(
            study
                .values()
                .to_rows()
                .iter()
                .all(|v| matches!(v, IndicatorValue::None))
        );
        // OLS of [1,2,4]: intercept 5/6, slope 3/2, SSE 1/6, offset 2*sqrt(SSE/2); residuals
        // 1/6, -1/3, 1/6 put the highest high 7/6 above the line and the lowest low 4/3 below.
        // OLS of [2,4,2]: intercept 8/3, slope 0, SSE 8/3; residuals -2/3, 4/3, -2/3 give 11/6
        // and 11/3. The corrected [2,4,6] is fitted exactly, its high 2 and low 3 away.
        for (len, edit, intercept, slope, offset, highest, lowest) in [
            (
                3,
                None,
                5.0 / 6.0,
                1.5,
                1.0 / 3.0_f64.sqrt(),
                7.0 / 6.0,
                4.0 / 3.0,
            ),
            (
                4,
                None,
                8.0 / 3.0,
                0.0,
                4.0 / 3.0_f64.sqrt(),
                11.0 / 6.0,
                11.0 / 3.0,
            ),
            (4, Some(6.0), 2.0, 2.0, 0.0, 2.0, 3.0),
        ] {
            if let Some(close) = edit {
                bars[3].close = close;
                bars[3].high = close + spread[3].0;
                bars[3].low = close - spread[3].1;
            }
            study.update(&bars[..len], len - 1);
            assert_eq!(study.values().len(), len);
            let above = if use_upper { offset } else { highest };
            let below = if use_lower { offset } else { lowest };
            for (i, value) in study.values().to_rows().iter().enumerate() {
                if i < len - 3 {
                    assert!(matches!(value, IndicatorValue::None));
                    continue;
                }
                let IndicatorValue::Multiple(lines) = value else {
                    panic!("{value:?}")
                };
                let middle = intercept + slope * (i - (len - 3)) as f64;
                for (got, want) in lines.iter().zip([middle + above, middle, middle - below]) {
                    assert!((got - want).abs() < 1e-12, "{value:?}: {want}");
                }
            }
        }
    }
    assert_eq!(study.correlation(), Some(1.0));
    assert_eq!(study.r_squared(), Some(1.0));
    let mut open =
        LinearRegressionChannel::new(3, 2.0).with_source(crate::model::PriceSource::Open);
    open.calculate(&bars);
    // Opens remain [2,4,2] in the trailing window after the close was corrected to 6.
    let IndicatorValue::Multiple(lines) = &open.values().to_rows()[3] else {
        panic!("missing open fit")
    };
    assert!((lines[1] - 8.0 / 3.0).abs() < 1e-12);
    assert_eq!(open.correlation(), Some(0.0));
}

/// Each MA Channel offset draws its own line that many bars later, or earlier when negative.
#[test]
fn ma_channel_draws_each_line_its_own_bars_later() {
    let bars: Vec<_> = [(2.0, 1.0), (4.0, 1.0), (6.0, 4.0), (8.0, 4.0)]
        .into_iter()
        .enumerate()
        .map(|(i, (high, low))| {
            Bar::new(
                Utc.timestamp_opt(i as i64, 0).unwrap(),
                low,
                high,
                low,
                low,
                1.0,
            )
        })
        .collect();
    let mut study = MAChannel::new(2, 3).with_offsets(1, -1);
    study.calculate(&bars);
    // Upper means 3, 5 and 7 on bars 1 to 3; lower means 2 and 3 on bars 2 and 3.
    let drawn = |line, bars| {
        (0..bars)
            .map(|bar| study.plot_value(line, bar))
            .collect::<Vec<_>>()
    };
    assert_eq!(drawn(0, 5), [None, None, Some(3.0), Some(5.0), Some(7.0)]);
    assert_eq!(drawn(1, 4), [None, Some(2.0), Some(3.0), None]);
}

/// The configurable cross, triple and ribbon presets are reachable by their catalogue names.
#[test]
fn moving_average_combinations_mark_only_actual_crossings() {
    let factory = super::IndicatorFactory::new();
    for name in ["SMA/EMA Cross", "Triple MA", "MA Ribbon"] {
        assert!(factory.create(name).is_some(), "missing {name}");
    }
    use crate::studies::{AverageLine, AverageType, CrossDirection, MACombination};
    let mut bars: Vec<_> = [2.0, 1.0, 1.0, 0.0, 2.0, 2.0, 3.0, 1.0, 1.0, 0.0, 2.0]
        .into_iter()
        .enumerate()
        .map(|(i, c)| Bar::new(Utc.timestamp_opt(i as i64, 0).unwrap(), c, c, c, c, 1.0))
        .collect();
    let lines = vec![
        AverageLine::new(AverageType::Simple, 1, egui::Color32::BLUE),
        AverageLine::new(AverageType::Simple, 2, egui::Color32::RED),
    ];
    let mut study = MACombination::new(lines.clone()).unwrap();
    study.calculate(&bars);
    let crossings = |s: &MACombination| {
        s.markers()
            .iter()
            .map(|m| (m.bar, m.direction))
            .collect::<Vec<_>>()
    };
    assert_eq!(
        crossings(&study),
        vec![
            (4, CrossDirection::Up),
            (7, CrossDirection::Down),
            (10, CrossDirection::Up)
        ]
    );
    // Revising the last bar removes the now-unconfirmed crossing.
    bars[10].close = 0.0;
    study.update(&bars, 10);
    assert_eq!(
        crossings(&study),
        vec![(4, CrossDirection::Up), (7, CrossDirection::Down)]
    );
    bars[6].close = f64::NAN;
    study.update(&bars, 6);
    assert_eq!(crossings(&study), vec![(4, CrossDirection::Up)]);
    for count in [0, 1, 15] {
        assert!(MACombination::new(vec![lines[0].clone(); count]).is_err());
    }
    assert!(
        MACombination::new(lines)
            .unwrap()
            .with_crossing_pair(0, 2)
            .is_err()
    );
}
