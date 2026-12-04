use super::Footprint;

impl Footprint {
    /// Whether this quote is exactly the tick `level_of` would round to, before row grouping.
    /// Quotes denote their shortest round-trip decimals. Require a normal tick, zero or a
    /// normal price, and fewer than 2^53 ticks with no aliasing at this price's float spacing.
    pub(crate) fn price_on_tick(tick: f64, price: f64) -> bool {
        let price = price.abs();
        if !tick.is_normal() || tick <= 0.0 || !price.is_finite() || price.is_subnormal() {
            return false;
        }
        if price == 0.0 {
            return true;
        }
        let level = (price / tick).round();
        let spacing = price.next_up() - price;
        if !(1.0..(1_u64 << 53) as f64).contains(&level) || spacing > tick {
            return false;
        }

        // For common quotes, work in integer hundred-millionths. Up to 15 significant
        // decimal digits round-trip uniquely, and both integer factors and their product are exact.
        const SCALE: f64 = 100_000_000.0;
        let units = (tick * SCALE).round();
        let quote = units * level;
        if quote <= 1e15 && units / SCALE == tick {
            return quote / SCALE == price;
        }

        let level = level as u64;
        if decimal_product(tick, level) != decimal_product(price, 1) {
            return false;
        }
        // At equal spacing, a neighboring decimal tick must not round to this same float.
        spacing < tick
            || [level - 1, level + 1].into_iter().all(|other| {
                let (digits, exponent) = decimal_product(tick, other);
                format!("{digits}e{exponent}").parse::<f64>().unwrap() != price
            })
    }
}

/// The exact decimal product of a positive normal quote and a nonzero, at most 54-bit count.
fn decimal_product(value: f64, count: u64) -> (u128, i32) {
    let quote = format!("{value:e}");
    let (mantissa, exponent) = quote.split_once('e').unwrap();
    let mut exponent = exponent.parse::<i32>().unwrap()
        - mantissa
            .split_once('.')
            .map_or(0, |(_, tail)| tail.len() as i32);
    // At most 17 digits from the float and 16 from the count fit in u128.
    let mut digits = mantissa
        .bytes()
        .filter(u8::is_ascii_digit)
        .fold(0_u128, |n, b| n * 10 + u128::from(b - b'0'))
        * u128::from(count);
    while digits != 0 && digits.is_multiple_of(10) {
        digits /= 10;
        exponent += 1;
    }
    (digits, exponent)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn original_tick_accepts_decimal_quotes_but_not_adjacent_floats() {
        for (tick, price) in [
            (0.25, 7.25_f64),
            (0.1, 0.3),
            (0.05, 12.35),
            (1e-120, 7e-120),
        ] {
            for price in [price, -price] {
                assert!(Footprint::price_on_tick(tick, price), "{price} on {tick}");
                for other in [price.next_up(), price.next_down(), price + tick / 2.0] {
                    assert!(!Footprint::price_on_tick(tick, other), "{other} on {tick}");
                }
            }
        }
    }

    #[test]
    fn original_tick_requires_a_distinct_placeable_level() {
        let limit = (1_u64 << 53) as f64;
        for sign in [-1.0, 1.0] {
            assert!(Footprint::price_on_tick(1.0, sign * (limit - 1.0)));
            assert!(!Footprint::price_on_tick(1.0, sign * limit));
            assert!(Footprint::price_on_tick(1.0, sign * 0.0));
        }
        for price in [f64::NAN, f64::INFINITY, f64::MAX, f64::from_bits(1)] {
            assert!(!Footprint::price_on_tick(1.0, price));
        }
        assert!(!Footprint::price_on_tick(f64::from_bits(1), 0.0));
        assert!(!Footprint::price_on_tick(0.1, 700_000_000_000_000.0));
        // The decimal is a whole number of ticks but binary division rounds to the next tick.
        assert!(!Footprint::price_on_tick(0.03, 100_000_000_000_000.23));
    }
}
