/// Shadows at most this fraction of the body are absent; also the marubozu tolerance.
const SHADOW: f64 = 0.05;
/// A doji body is at most this fraction of the range.
const DOJI_BODY: f64 = 0.05;
/// Prices within this fraction of the body average are equal (tweezers, on neck).
const EQUAL: f64 = 0.05;
/// How many times the body a hammer's or shooting star's long shadow is at least.
const FACTOR: f64 = 2.0;
/// Bars in the body average.
pub(super) const BODY_AVERAGE: usize = 14;
/// Values this close compare equal in every rule, so a price exactly on a bound in decimal is on
/// it whatever its binary rounding.
const TIE: f64 = 1e-10;

/// `a` above `b` by more than [`TIE`].
fn above(a: f64, b: f64) -> bool {
    a > b + TIE
}
/// `a` below `b` by more than [`TIE`].
fn below(a: f64, b: f64) -> bool {
    a < b - TIE
}
/// `a` at least `b`, within [`TIE`].
fn at_least(a: f64, b: f64) -> bool {
    a >= b - TIE
}
/// `a` at most `b`, within [`TIE`].
fn at_most(a: f64, b: f64) -> bool {
    a <= b + TIE
}
/// `a` and `b` within [`TIE`] of each other; equal infinities stay equal.
fn same(a: f64, b: f64) -> bool {
    a == b || (a - b).abs() <= TIE
}

/// One bar with its body average and trend, the inputs every rule reads.
#[derive(Clone, Copy, Debug)]
pub(super) struct Candle {
    pub(super) open: f64,
    pub(super) high: f64,
    pub(super) low: f64,
    pub(super) close: f64,
    pub(super) average: f64,
    pub(super) down: bool,
    pub(super) up: bool,
}

impl Candle {
    fn top(&self) -> f64 {
        self.open.max(self.close)
    }
    fn bottom(&self) -> f64 {
        self.open.min(self.close)
    }
    fn body(&self) -> f64 {
        self.top() - self.bottom()
    }
    fn middle(&self) -> f64 {
        self.bottom() + self.body() / 2.0
    }
    fn upper(&self) -> f64 {
        self.high - self.top()
    }
    fn lower(&self) -> f64 {
        self.bottom() - self.low
    }
    fn range(&self) -> f64 {
        self.high - self.low
    }
    fn white(&self) -> bool {
        below(self.open, self.close)
    }
    fn black(&self) -> bool {
        above(self.open, self.close)
    }
    fn long(&self) -> bool {
        above(self.body(), self.average)
    }
    fn small(&self) -> bool {
        below(self.body(), self.average)
    }
    fn has_upper(&self) -> bool {
        above(self.upper(), SHADOW * self.body())
    }
    fn has_lower(&self) -> bool {
        above(self.lower(), SHADOW * self.body())
    }
    fn doji_body(&self) -> bool {
        above(self.range(), 0.0) && at_most(self.body(), self.range() * DOJI_BODY)
    }
    fn doji(&self) -> bool {
        let (upper, lower) = (self.upper(), self.lower());
        // Each shadow differs from the other by less than its own length.
        self.doji_body()
            && (same(upper, lower)
                || (below((upper - lower).abs(), lower) && below((lower - upper).abs(), upper)))
    }
    fn marubozu(&self) -> bool {
        self.long()
            && at_most(self.upper(), SHADOW * self.body())
            && at_most(self.lower(), SHADOW * self.body())
    }
    /// The hammer and hanging man shape.
    fn hammer(&self) -> bool {
        self.small()
            && above(self.body(), 0.0)
            && above(self.bottom(), (self.high + self.low) / 2.0)
            && at_least(self.lower(), FACTOR * self.body())
            && !self.has_upper()
    }
    /// The inverted hammer and shooting star shape.
    fn inverted_hammer(&self) -> bool {
        self.small()
            && above(self.body(), 0.0)
            && below(self.top(), (self.high + self.low) / 2.0)
            && at_least(self.upper(), FACTOR * self.body())
            && !self.has_lower()
    }
    fn spinning_top(&self) -> bool {
        at_least(self.lower(), self.range() * 0.34)
            && at_least(self.upper(), self.range() * 0.34)
            && !self.doji_body()
    }
    fn equal(&self, a: f64, b: f64) -> bool {
        at_most((a - b).abs(), self.average * EQUAL)
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Side {
    Bullish,
    Bearish,
    Neutral,
}

impl Side {
    /// The line of All Candlestick Patterns that marks this side.
    pub(super) const fn line(self) -> usize {
        match self {
            Self::Bullish => 0,
            Self::Bearish => 1,
            Self::Neutral => 2,
        }
    }
}

/// A pattern's toggle label, chart abbreviation, rule in words, side, bar count, whether the
/// rule reads the trend, and rule over exactly that many bars, oldest first.
pub(super) struct Pattern {
    pub(super) label: &'static str,
    pub(super) abbr: &'static str,
    pub(super) rule: &'static str,
    pub(super) side: Side,
    pub(super) bars: usize,
    /// Whether the rule reads a bar's trend, so that the pattern's own study offers the trend
    /// rule.
    pub(super) trend: bool,
    pub(super) found: fn(&[Candle]) -> bool,
}

/// A pattern whose rule reads the trend.
const fn pattern(
    label: &'static str,
    abbr: &'static str,
    rule: &'static str,
    side: Side,
    bars: usize,
    found: fn(&[Candle]) -> bool,
) -> Pattern {
    Pattern {
        label,
        abbr,
        rule,
        side,
        bars,
        trend: true,
        found,
    }
}

/// A pattern whose rule has no trend condition, so the trend rule never changes its marks.
const fn trendless(
    label: &'static str,
    abbr: &'static str,
    rule: &'static str,
    side: Side,
    bars: usize,
    found: fn(&[Candle]) -> bool,
) -> Pattern {
    Pattern {
        label,
        abbr,
        rule,
        side,
        bars,
        trend: false,
        found,
    }
}

use Side::{Bearish, Bullish, Neutral};

/// Every pattern, in the order of the toggles.
pub(super) const PATTERNS: [Pattern; 44] = [
    pattern(
        "Abandoned Baby - Bearish",
        "AB",
        "In an uptrend, a doji gaps above a white candle, then a black candle gaps below the doji.",
        Bearish,
        3,
        |c| {
            matches!(c, [p2, p1, b] if p2.up && p2.white() && p1.doji_body()
            && below(p2.high, p1.low) && b.black() && above(p1.low, b.high))
        },
    ),
    pattern(
        "Abandoned Baby - Bullish",
        "AB",
        "In a downtrend, a doji gaps below a black candle, then a white candle gaps above the doji.",
        Bullish,
        3,
        |c| {
            matches!(c, [p2, p1, b] if p2.down && p2.black() && p1.doji_body()
            && above(p2.low, p1.high) && b.white() && below(p1.high, b.low))
        },
    ),
    pattern(
        "Dark Cloud Cover - Bearish",
        "DCC",
        "In an uptrend, a black candle opens at or above the high of a long white candle and closes below the middle of its body.",
        Bearish,
        2,
        |c| {
            matches!(c, [p, b] if p.up && p.white() && p.long() && b.black() && at_least(b.open, p.high)
            && below(b.close, p.middle()) && above(b.close, p.open))
        },
    ),
    trendless(
        "Doji",
        "D",
        "The open and close are almost equal, between shadows of similar length.",
        Neutral,
        1,
        |c| matches!(c, [b] if b.doji() && above(b.upper(), b.body()) && above(b.lower(), b.body())),
    ),
    pattern(
        "Doji Star - Bearish",
        "DS",
        "In an uptrend, a doji gaps above the body of a long white candle.",
        Bearish,
        2,
        |c| matches!(c, [p, b] if b.up && p.white() && p.long() && b.doji_body() && above(b.bottom(), p.top())),
    ),
    pattern(
        "Doji Star - Bullish",
        "DS",
        "In a downtrend, a doji gaps below the body of a long black candle.",
        Bullish,
        2,
        |c| matches!(c, [p, b] if b.down && p.black() && p.long() && b.doji_body() && below(b.top(), p.bottom())),
    ),
    pattern(
        "Downside Tasuki Gap - Bearish",
        "DTG",
        "In a downtrend, a small black candle gaps below a long black one, then a white candle closes inside the gap or on its edge.",
        Bearish,
        3,
        |c| {
            matches!(c, [p2, p1, b] if b.down && p2.long() && p2.black() && p1.small() && p1.black()
            && below(p1.top(), p2.bottom()) && b.white() && at_least(b.close, p1.top()) && at_most(b.close, p2.bottom()))
        },
    ),
    pattern(
        "Dragonfly Doji - Bullish",
        "DD",
        "In a downtrend, the open and close are almost equal at the high, above a long lower shadow.",
        Bullish,
        1,
        |c| matches!(c, [b] if b.down && b.doji_body() && at_most(b.upper(), b.body())),
    ),
    pattern(
        "Engulfing - Bearish",
        "BE",
        "In an uptrend, a long black body covers the body of the small white candle before it.",
        Bearish,
        2,
        |c| {
            matches!(c, [p, b] if b.up && b.black() && b.long() && p.white() && p.small()
            && at_most(b.close, p.open) && at_least(b.open, p.close) && (below(b.close, p.open) || above(b.open, p.close)))
        },
    ),
    pattern(
        "Engulfing - Bullish",
        "BE",
        "In a downtrend, a long white body covers the body of the small black candle before it.",
        Bullish,
        2,
        |c| {
            matches!(c, [p, b] if b.down && b.white() && b.long() && p.black() && p.small()
            && at_least(b.close, p.open) && at_most(b.open, p.close) && (above(b.close, p.open) || below(b.open, p.close)))
        },
    ),
    pattern(
        "Evening Doji Star - Bearish",
        "EDS",
        "In an uptrend, a doji gaps above a long white candle, then a long black candle gaps below the doji and closes into the lower half of the white body.",
        Bearish,
        3,
        |c| matches!(c, [p2, p1, b] if p1.doji_body() && evening_star(p2, p1, b)),
    ),
    pattern(
        "Evening Star - Bearish",
        "ES",
        "In an uptrend, a small body gaps above a long white candle, then a long black candle gaps below it and closes into the lower half of the white body.",
        Bearish,
        3,
        |c| matches!(c, [p2, p1, b] if p1.small() && evening_star(p2, p1, b)),
    ),
    pattern(
        "Falling Three Methods - Bearish",
        "FTM",
        "In a downtrend, three small white candles stay within the range of a long black candle, then another long black candle closes below its close.",
        Bearish,
        5,
        |c| {
            matches!(c, [p4, inner @ .., b] if p4.down && p4.long() && p4.black()
            && inner.iter().all(|p| p.small() && p.white() && above(p.open, p4.low) && below(p.close, p4.high))
            && b.long() && b.black() && below(b.close, p4.close))
        },
    ),
    pattern(
        "Falling Window - Bearish",
        "FW",
        "In a downtrend, the high stays below the previous low, leaving a gap.",
        Bearish,
        2,
        |c| matches!(c, [p, b] if p.down && !same(p.range(), 0.0) && !same(b.range(), 0.0) && below(b.high, p.low)),
    ),
    trendless(
        "Gravestone Doji - Bearish",
        "GD",
        "The open and close are almost equal at the low, under a long upper shadow.",
        Bearish,
        1,
        |c| matches!(c, [b] if b.doji_body() && at_most(b.lower(), b.body())),
    ),
    pattern(
        "Hammer - Bullish",
        "H",
        "In a downtrend, a small body at the top of the range, with a lower shadow at least twice the body and no upper shadow.",
        Bullish,
        1,
        |c| matches!(c, [b] if b.down && b.hammer()),
    ),
    pattern(
        "Hanging Man - Bearish",
        "HM",
        "In an uptrend, a small body at the top of the range, with a lower shadow at least twice the body and no upper shadow.",
        Bearish,
        1,
        |c| matches!(c, [b] if b.up && b.hammer()),
    ),
    pattern(
        "Harami - Bearish",
        "BH",
        "In an uptrend, a small black candle lies within the body of the long white candle before it.",
        Bearish,
        2,
        |c| matches!(c, [p, b] if p.up && p.long() && p.white() && b.black() && b.small() && inside(p, b)),
    ),
    pattern(
        "Harami - Bullish",
        "BH",
        "In a downtrend, a small white candle lies within the body of the long black candle before it.",
        Bullish,
        2,
        |c| matches!(c, [p, b] if p.down && p.long() && p.black() && b.white() && b.small() && inside(p, b)),
    ),
    pattern(
        "Harami Cross - Bearish",
        "HC",
        "In an uptrend, a doji lies within the body of the long white candle before it.",
        Bearish,
        2,
        |c| matches!(c, [p, b] if p.up && p.long() && p.white() && b.doji_body() && inside(p, b)),
    ),
    pattern(
        "Harami Cross - Bullish",
        "HC",
        "In a downtrend, a doji lies within the body of the long black candle before it.",
        Bullish,
        2,
        |c| matches!(c, [p, b] if p.down && p.long() && p.black() && b.doji_body() && inside(p, b)),
    ),
    pattern(
        "Inverted Hammer - Bullish",
        "IH",
        "In a downtrend, a small body at the bottom of the range, with an upper shadow at least twice the body and no lower shadow.",
        Bullish,
        1,
        |c| matches!(c, [b] if b.down && b.inverted_hammer()),
    ),
    trendless(
        "Kicking - Bearish",
        "K",
        "A long black body with almost no shadows gaps below a long white body with almost no shadows.",
        Bearish,
        2,
        |c| matches!(c, [p, b] if p.white() && p.marubozu() && b.black() && b.marubozu() && above(p.low, b.high)),
    ),
    trendless(
        "Kicking - Bullish",
        "K",
        "A long white body with almost no shadows gaps above a long black body with almost no shadows.",
        Bullish,
        2,
        |c| matches!(c, [p, b] if p.black() && p.marubozu() && b.white() && b.marubozu() && below(p.high, b.low)),
    ),
    trendless(
        "Long Lower Shadow - Bullish",
        "LLS",
        "The lower shadow is longer than three quarters of the range.",
        Bullish,
        1,
        |c| matches!(c, [b] if above(b.lower(), b.range() * 0.75)),
    ),
    trendless(
        "Long Upper Shadow - Bearish",
        "LUS",
        "The upper shadow is longer than three quarters of the range.",
        Bearish,
        1,
        |c| matches!(c, [b] if above(b.upper(), b.range() * 0.75)),
    ),
    trendless(
        "Marubozu Black - Bearish",
        "MB",
        "A long black body with almost no shadows.",
        Bearish,
        1,
        |c| matches!(c, [b] if b.black() && b.marubozu()),
    ),
    trendless(
        "Marubozu White - Bullish",
        "MW",
        "A long white body with almost no shadows.",
        Bullish,
        1,
        |c| matches!(c, [b] if b.white() && b.marubozu()),
    ),
    pattern(
        "Morning Doji Star - Bullish",
        "MDS",
        "In a downtrend, a doji gaps below a long black candle, then a long white candle gaps above the doji and closes into the upper half of the black body.",
        Bullish,
        3,
        |c| matches!(c, [p2, p1, b] if p1.doji_body() && morning_star(p2, p1, b)),
    ),
    pattern(
        "Morning Star - Bullish",
        "MS",
        "In a downtrend, a small body gaps below a long black candle, then a long white candle gaps above it and closes into the upper half of the black body.",
        Bullish,
        3,
        |c| matches!(c, [p2, p1, b] if p1.small() && morning_star(p2, p1, b)),
    ),
    pattern(
        "On Neck - Bearish",
        "ON",
        "In a downtrend, a small white candle opens below the close of a long black candle and closes at its low.",
        Bearish,
        2,
        |c| {
            matches!(c, [p, b] if b.down && p.black() && p.long() && b.white() && b.small()
            && below(b.open, p.close) && !same(b.range(), 0.0) && b.equal(b.close, p.low))
        },
    ),
    pattern(
        "Piercing - Bullish",
        "P",
        "In a downtrend, a white candle opens at or below the low of a long black candle and closes above the middle of its body.",
        Bullish,
        2,
        |c| {
            matches!(c, [p, b] if p.down && p.black() && p.long() && b.white() && at_most(b.open, p.low)
            && above(b.close, p.middle()) && below(b.close, p.open))
        },
    ),
    pattern(
        "Rising Three Methods - Bullish",
        "RTM",
        "In an uptrend, three small black candles stay within the range of a long white candle, then another long white candle closes above its close.",
        Bullish,
        5,
        |c| {
            matches!(c, [p4, inner @ .., b] if p4.up && p4.long() && p4.white()
            && inner.iter().all(|p| p.small() && p.black() && below(p.open, p4.high) && above(p.close, p4.low))
            && b.long() && b.white() && above(b.close, p4.close))
        },
    ),
    pattern(
        "Rising Window - Bullish",
        "RW",
        "In an uptrend, the low stays above the previous high, leaving a gap.",
        Bullish,
        2,
        |c| matches!(c, [p, b] if p.up && !same(p.range(), 0.0) && !same(b.range(), 0.0) && above(b.low, p.high)),
    ),
    pattern(
        "Shooting Star - Bearish",
        "SS",
        "In an uptrend, a small body at the bottom of the range, with an upper shadow at least twice the body and no lower shadow.",
        Bearish,
        1,
        |c| matches!(c, [b] if b.up && b.inverted_hammer()),
    ),
    trendless(
        "Spinning Top Black",
        "STB",
        "A black body larger than a doji, with each shadow at least 34% of the range.",
        Neutral,
        1,
        |c| matches!(c, [b] if b.black() && b.spinning_top()),
    ),
    trendless(
        "Spinning Top White",
        "STW",
        "A white body larger than a doji, with each shadow at least 34% of the range.",
        Neutral,
        1,
        |c| matches!(c, [b] if b.white() && b.spinning_top()),
    ),
    trendless(
        "Three Black Crows - Bearish",
        "3BC",
        "Three long black candles, each opening within the previous body and closing lower, near its low.",
        Bearish,
        3,
        |c| {
            matches!(c, [p2, p1, b] if [p2, p1, b].iter().all(|x| x.long() && x.black() && below(x.lower(), x.range() * SHADOW))
            && below(b.close, p1.close) && below(p1.close, p2.close)
            && above(b.open, p1.close) && below(b.open, p1.open) && above(p1.open, p2.close) && below(p1.open, p2.open))
        },
    ),
    trendless(
        "Three White Soldiers - Bullish",
        "3WS",
        "Three long white candles, each opening within the previous body and closing higher, near its high.",
        Bullish,
        3,
        |c| {
            matches!(c, [p2, p1, b] if [p2, p1, b].iter().all(|x| x.long() && x.white() && below(x.upper(), x.range() * SHADOW))
            && above(b.close, p1.close) && above(p1.close, p2.close)
            && below(b.open, p1.close) && above(b.open, p1.open) && below(p1.open, p2.close) && above(p1.open, p2.open))
        },
    ),
    pattern(
        "Tri-Star - Bearish",
        "3S",
        "In an uptrend, three dojis, the middle one gapping above the other two.",
        Bearish,
        3,
        |c| {
            matches!(c, [p2, p1, b] if p2.doji() && p1.doji() && b.doji() && p2.up
            && above(p1.bottom(), p2.top()) && above(p1.bottom(), b.top()))
        },
    ),
    pattern(
        "Tri-Star - Bullish",
        "3S",
        "In a downtrend, three dojis, the middle one gapping below the other two.",
        Bullish,
        3,
        |c| {
            matches!(c, [p2, p1, b] if p2.doji() && p1.doji() && b.doji() && p2.down
            && below(p1.top(), p2.bottom()) && below(p1.top(), b.bottom()))
        },
    ),
    pattern(
        "Tweezer Bottom - Bullish",
        "TB",
        "In a downtrend, a white candle makes the same low as the long black candle before it.",
        Bullish,
        2,
        |c| {
            matches!(c, [p, b] if p.down && p.long() && p.black() && b.white()
            && (!b.doji_body() || (b.has_upper() && b.has_lower())) && b.equal(b.low, p.low))
        },
    ),
    pattern(
        "Tweezer Top - Bearish",
        "TT",
        "In an uptrend, a black candle makes the same high as the long white candle before it.",
        Bearish,
        2,
        |c| {
            matches!(c, [p, b] if p.up && p.long() && p.white() && b.black()
            && (!b.doji_body() || (b.has_upper() && b.has_lower())) && b.equal(b.high, p.high))
        },
    ),
    pattern(
        "Upside Tasuki Gap - Bullish",
        "UTG",
        "In an uptrend, a small white candle gaps above a long white one, then a black candle closes inside the gap or on its edge.",
        Bullish,
        3,
        |c| {
            matches!(c, [p2, p1, b] if b.up && p2.long() && p2.white() && p1.small() && p1.white()
            && above(p1.bottom(), p2.top()) && b.black() && at_least(b.close, p2.top()) && at_most(b.close, p1.bottom()))
        },
    ),
];

/// `b`'s range, shadows included, within `p`'s body.
fn inside(p: &Candle, b: &Candle) -> bool {
    at_most(b.high, p.top()) && at_least(b.low, p.bottom())
}

/// The evening star rule after the middle bar's body test.
fn evening_star(p2: &Candle, p1: &Candle, b: &Candle) -> bool {
    b.up && p2.long()
        && p2.white()
        && above(p1.bottom(), p2.top())
        && b.long()
        && b.black()
        && at_most(b.bottom(), p2.middle())
        && above(b.bottom(), p2.bottom())
        && above(p1.bottom(), b.top())
}

/// The morning star rule after the middle bar's body test.
fn morning_star(p2: &Candle, p1: &Candle, b: &Candle) -> bool {
    b.down
        && p2.long()
        && p2.black()
        && below(p1.top(), p2.bottom())
        && b.long()
        && b.white()
        && at_least(b.top(), p2.middle())
        && below(b.top(), p2.top())
        && below(p1.top(), b.bottom())
}
