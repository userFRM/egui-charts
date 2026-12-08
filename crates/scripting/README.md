# egui-charts-scripting

Scripts that add studies to [egui-charts](https://github.com/userFRM/egui-charts). A script is a
short program that runs once per bar, oldest bar first, and writes the study's outputs for that
bar. It reads the bar's prices and their history, the studies of the registry, other histories the
chart supplies, its own inputs and its own persistent state. It cannot read files, the network, the
clock, a random source or later bars, so it gives the same outputs for the same bars on every run,
and a live update gives the outputs of a full calculation bit for bit.

The language is [Rhai](https://rhai.rs) with a fixed set of declarations, series and helpers. A
script compiles into a `CustomIndicator`, so the chart's settings dialog shows its inputs and the
style tab its plots, and a host registers it in the study registry like any other study:

```rust
use egui_charts::model::Bar;
use egui_charts::studies::{Calculation, Indicator, IndicatorFactory};
use egui_charts_scripting::Script;

let source = r#"
    input length = length("Length", 3, 1, 100);
    plot("Average", sma(close, length));
"#;
let mut factory = IndicatorFactory::new();
let script = Script::compile("Average close", source, &factory)?;

let bars: Vec<Bar> = [1.0, 2.0, 3.0, 4.0]
    .into_iter()
    .enumerate()
    .map(|(i, close)| {
        let time = chrono::DateTime::from_timestamp(i as i64 * 60, 0).unwrap();
        Bar::new(time, close, close, close, close, 1.0)
    })
    .collect();
// A host refuses a script whose calculation fails before it shows it.
script.check(&bars)?;

let mut study = script.study();
study.calculate(&bars);
// The study calculates away from the UI thread; a chart asks again on every frame.
while matches!(study.calculation(), Some(Calculation::Running(_))) {
    study.update(&bars, bars.len());
}
assert_eq!(study.values().value(0, 2), Some(2.0));
assert_eq!(study.values().value(0, 3), Some(3.0));

let registered = script.clone();
assert!(factory.register_in(IndicatorFactory::PERSONAL, "Average close", move || {
    Box::new(registered.study())
}));
# Ok::<(), Box<dyn std::error::Error>>(())
```

Layouts and study templates store the registered name and the input values, so a host that
registers its saved scripts at start-up restores charts with script studies unchanged. A script
that places orders is a strategy for the library's backtester; see [Strategies](#strategies).

`egui_charts_scripting::examples()` returns the scripts written for this crate: a relative
strength index restated from Wilder's averages, a moving average cross, a price channel breakout
and a volume spike.

## A script

```text
// Relative strength from Wilder's average gain and loss.
display(overlay = false, format = 2);

input length = length("Length", 14, 1, 500);

state previous = na;    // the last finite close
state count = 0;        // changes seen
state up = 0.0;         // average gain
state down = 0.0;       // average loss

let value = na;
if !is_na(close) {
    if !is_na(previous) {
        let change = close - previous;
        let gain = if change > 0.0 { change } else { 0.0 };
        let loss = if change < 0.0 { -change } else { 0.0 };
        count += 1;
        if count <= length {
            up += gain;
            down += loss;
            if count == length {
                up /= length;
                down /= length;
            }
        } else {
            up = (up * (length - 1) + gain) / length;
            down = (down * (length - 1) + loss) / length;
        }
        if count >= length {
            value = if up + down > 0.0 { 100.0 * up / (up + down) } else { 50.0 };
        }
    }
    previous = close;
}
plot("RSI", value, color = "#7E57C2");
plot("Upper", 70.0);
plot("Lower", 30.0);
fill("Upper", "Lower", color = "#7E57C220");
```

The whole text is the program of one bar. Rhai's expressions and control flow work: `let`, `if`
and `else` as statements and expressions, `while`, `loop`, `for i in 0..n`, `break`,
`continue`, `switch`, functions with `fn`, integer and floating-point arithmetic, strings, arrays
and maps. Functions see only their parameters, so a function that needs a series or `bars` takes
it as one: `fn slope(s, n) { (s - s[n]) / n }`. There are no anonymous functions or closures: an
array function such as `filter` takes a declared function as `Fn("name")`.

## Values

| Type | Written as | Missing value |
| --- | --- | --- |
| number | `1.5`, results of arithmetic on series | `na` |
| int | `14`, `length` and `int` inputs | none |
| bool | `true`, comparisons | none |
| string | `"text"`, `choice`, `text`, `symbol` and `interval` inputs | none |
| series | `open high low close volume hl2 hlc3 ohlc4 time bar_index`, `series` declarations, `source` inputs, `study(...)` calls, the fields of `bars` such as `NAME.close` | `na` on a bar |
| bars | `bars` declarations | none |
| color | `rgb(...)`, `rgba(...)`, `color` inputs; `"#RRGGBB"` where a colour is taken | `na` |

A series has one value per bar. In arithmetic, a comparison or a helper argument it stands for
its value on the current bar; `s[n]` is its value `n` bars ago, and `s[0]` the current one. An
offset before the first bar gives `na`; a negative offset is an error, since a script never reads
a later bar. Every loaded bar can be read: there is no lookback limit. `time` is the bar's open
time in milliseconds since 1970-01-01 UTC, and `bar_index` the bar's number from 0. Price series,
inputs, declared series and `bars` are constants; a script cannot assign to them.

Any other value has no history: after `let d = close - open;`, reading `d[1]` is an error that
asks to declare `series d = close - open;` instead.

`na` is a number. Arithmetic with `na` gives `na`, and every comparison with it is false except
`!=`, so a script tests with `is_na(x)`. `nz(x)` is `x`, or 0 when it is missing, and `nz(x, y)`
is `x` or `y`. A plot of `na` or of an infinite number leaves the bar empty. Dividing an int by
zero is an error; dividing a number by zero gives an infinite value, which plots as missing.

## Declarations

The arguments of a declaration are literals: numbers with an optional `-`, strings, `true`,
`false`, `na`, and a price name where a source is expected. Only the value of `series` and
`plot` is an expression. A declaration may stand anywhere a statement can, but it does not
depend on control flow: an `input` inside an `if` is still an input. Every declaration is read
and checked when the script compiles, before any bar runs.

- `display(overlay = BOOL, format = FORMAT, scale = SCALE);`, at most once, each option
  optional. `overlay = true` draws the study over the prices, the default a pane of its own.
  `format` is `"price"`, `"volume"`, `"percent"` or a number of decimals from 0 to 12, and
  `scale` is `"main"`, `"independent"` or `"none"`; both default to the study placement's own.
- `input NAME = KIND(LABEL, DEFAULT, ...);` declares an input with id `NAME`, which the settings
  dialog shows with `LABEL`. `NAME` holds its current value.

  | Kind | Value in the script |
  | --- | --- |
  | `length(label, default, min, max)` | int |
  | `int(label, default, min, max)` | int |
  | `float(label, default, min, max)` | number |
  | `bool(label, default)` | bool |
  | `choice(label, default, ["a", "b", ...])` | string, the chosen one |
  | `source(label, PRICE)`, `PRICE` one of `open high low close hl2 hlc3 ohlc4` | series |
  | `text(label, default)` | string |
  | `symbol(label, default)`, `""` for the chart's symbol | string |
  | `interval(label, default)`, `""` for the chart's interval | string, such as `"5min"`, `"1h"` or `"1D"` |
  | `color(label, default)`, `default` `"#RRGGBB"` or `"#RRGGBBAA"` | color |

  The default must lie within the bounds and the label must not be empty. The ids
  `plot_offset`, `calculation_symbol`, `calculation_timeframe` and `wait_for_close` belong to
  inputs the chart adds itself. Only the input with id `source` can read another study's output
  when the chart offers it; other `source` inputs read price fields only.
- `state NAME = LITERAL;` declares a variable that keeps its value from one bar to the next: the
  literal before the first bar, and afterwards whatever the script assigned on the bar before. A
  state that holds a series at the end of a bar keeps that series' value instead, so
  `previous = close;` carries the close to the next bar.
- `series NAME = EXPR;` declares a series the script computes. Each time the statement runs it
  stores a number as `NAME`'s value on the current bar; a bar on which it does not run holds
  `na`.
- `plot(TITLE, EXPR, color = COLOR, style = STYLE, offset = INT);` declares an output, numbered
  from 0 in source order, and stores its value on the current bar; the last store on a bar wins.
  `COLOR` is `"#RRGGBB"` or `"#RRGGBBAA"`, the plot's colour, or an expression the plot stores
  with its value, which colours each bar, see [Colours and drawings](#colours-and-drawings).
  `STYLE` is one of `"line"`, `"line_with_breaks"`, `"histogram"`, `"circles"`, `"step_line"`,
  `"step_line_with_breaks"`, `"step_line_with_diamonds"`, `"columns"`, `"crosses"`, `"area"`,
  `"area_with_breaks"`, `"triangle_up"`, `"triangle_down"`, `"bar_color"` and
  `"background_color"`. The last two paint the price bars or the pane's background in the plot's
  colour on each bar whose value is a number; `"bar_color"` needs `display(overlay = true)` before
  the plot. Titles are unique and not empty, and a constant line is a plot of a literal.
- `fill(A, B, color = "#...", inverted = "#...");` fills the band between two plots, named by
  title, or numbers. The plots come before the fill.

- `bars NAME = history(SYMBOL, INTERVAL);` declares another history, see
  [Other histories](#other-histories).

The [reference](#reference-and-completion) states how many of each a script may declare. The words
`display`, `input`, `state`, `series`, `bars`, `plot`, `fill` and `study` are reserved: a script
cannot use a variable or function of that name.

## Study calls

`study(NAME, ID = EXPR, ..., output = TITLE)` is an expression, the line of a study of the registry
as a series:

```rust
use egui_charts::studies::IndicatorFactory;
use egui_charts_scripting::Script;

let source = r#"
    let strength = study("RSI", period = 14);
    let lower = study("BB", std_dev = 2.5, output = "BB Lower");
    let smooth = study("RSI", source = study("EMA", period = 10));
    let breadth = study("Advance/Decline Ratio", timeframe = "1D");
    let daily = study("RSI", calculation_timeframe = "1D");
    plot("Below the band", if close < lower { strength } else { na });
    plot("Rising", if smooth > smooth[1] { smooth } else { na });
    plot("Breadth", breadth);
    plot("Daily strength", daily);
"#;
Script::compile("Band strength", source, &IndicatorFactory::new())?;
# Ok::<(), Box<dyn std::error::Error>>(())
```

`NAME` is a name `IndicatorFactory::list` gives. `ID` is the id of an input `Indicator::inputs`
gives for that study or the settings dialog adds, such as `source`; it is written as a string when
it is not a name or is a reserved word, as in `"periods [0]" = 5`. An input the call does not give
has the default the study declares, whatever defaults the host set, so a script computes the same
on every host.

| Input | Value |
| --- | --- |
| length, integer | int, or a number without a fraction |
| number | number or int |
| checkbox | bool |
| choice | string, the label chosen |
| text, symbol | string |
| interval | string, as for `bars` |
| interval a study picks, such as the Timeframe of Volume Delta | string, as for interval, or `""` for the one the study picks |
| source | price series, or a price of a `bars` history |

A series given to an input of another kind stands for its value on the current bar. The input
`source` of a study also takes the script's own input `source`, another `study` call, whose whole
column it reads, and a price of a `bars` history, such as `day.close`: the study is then computed
over the bars of that history, and on each chart bar the call reads its value on the bar of the
history that `day.close` reads there. It takes no declared series, which the script computes bar
by bar: the helpers read those. Colours, times of day and time zones take no value.

`output` is the title of a line as the chart shows it, such as `"BB Lower(20, 2.5)"`, or that title
without its last part in parentheses, `"BB Lower"`, where no other line has the same. Where several
lines share it, as the averages of a ribbon do, it is the title with the inputs given or the title
the same line has under the defaults. Without `output` the call reads the first line.

A study is computed once for each call in the source and each set of inputs given there, natively
and over every bar, so `study(...)[1]` is the study's value on the bar before, whether the call ran
on that bar or not. A script computes at most 64, so an input that changes on every bar fails on the
65th bar. Some studies cannot be called: those that calculate on their own, such as another script,
those without a line and those that need order flow other than the volume studies below. A called
study sees what the chart's own study sees: the chart's symbol, instrument, sessions, interval and events. One computed over the bars of a
`bars` history sees none of these, since they are the chart's. A study that reads other histories,
such as Advance/Decline Line, Advance/Decline Ratio, Cumulative Volume Index and Performance,
requests them from the chart through the script's study once a run has called it, and computes on
them as the chart's own study does, also as they update; until the chart supplies them it computes
as the chart's study does without them. So does a call that gives `calculation_symbol` or
`calculation_timeframe`, the Symbol and Interval of the settings dialog, `""` for the chart's: the
study is computed on the bars of that symbol and interval, and each chart bar reads it as the
chart shows the same study, the value on the latest bar closed when the chart bar closes; the latest
chart bar, which is still forming, reads the newest value, but of a longer interval the latest
closed by its open, unless Wait for interval close is off. Its values are missing until the chart
supplies those bars, and its input `source` takes a price. A script whose `source` input reads
another study's output retains that Source when a call discovers histories and reports that the
combination cannot run. Choose a price Source or disable the history call to
resume it. A strategy script cannot call a study that reads other histories.
Inputs such as Wait for interval close are the called study's own:
`study("Advance/Decline Ratio", timeframe = "1D", wait_for_close = false)`.

Volume Delta, Cumulative Volume Delta and Up/Down Volume read lower-interval candles of the chart's
symbol. With `aggregation = "Ticks"`, the first two read the chart's executions. The script's study
requests the candles and connects the executions once its calculation makes the call; its values
are `na` until the chart supplies them. Each call then gives the same values as the study on the
chart. Once executions are connected, the settings no longer offer another interval or symbol for
the script. `lower_interval = ""` uses the interval the study picks; setting an interval enables
Use custom timeframe, whose `custom_interval` input can turn it off while keeping that choice.

```rust
use egui_charts::studies::IndicatorFactory;
use egui_charts_scripting::Script;

let source = r#"
    let delta = study("Cumulative Volume Delta", lower_interval = "5min");
    let flow = study("Volume Delta", aggregation = "Ticks");
    plot("Delta", delta);
    plot("Executions", flow);
"#;
Script::compile("Delta", source, &IndicatorFactory::new())?;
# Ok::<(), Box<dyn std::error::Error>>(())
```

A few studies change the values of earlier bars once later ones arrive, as a zigzag does when it
moves its last point. A script that calls one reads on every bar the values of the latest
calculation, which later bars shaped, and recalculates in full whenever they change.

## Other histories

`bars NAME = history(SYMBOL, INTERVAL);` declares the bars of another symbol or interval, which the
study requests from the chart:

```rust
use egui_charts::studies::IndicatorFactory;
use egui_charts_scripting::Script;

let source = r#"
    input other = symbol("Symbol", "SPY");
    bars day = history("", "1D");
    bars index = history(other, "");
    let strength = study("RSI", period = 14);
    let daily = study("RSI", period = 14, source = day.close);
    plot("Trend", if close > day.close { strength } else { na });
    plot("Ratio", close / index.close);
    plot("Daily average", sma(day.close, 20));
    plot("Daily strength", daily);
"#;
Script::compile("Trend", source, &IndicatorFactory::new())?;
# Ok::<(), Box<dyn std::error::Error>>(())
```

`SYMBOL` is a string, `""` for the chart's symbol, or the name of a `symbol` input declared above,
and `INTERVAL` a string, `""` for the chart's interval, or the name of an `interval` input declared
above. An interval is written `"30s"`, `"5min"`, `"1h"`, `"1D"`, `"1W"` or `"1M"`. A plain number
counts minutes, and `m` in either case months: `"5min"` and `"5"` are five minutes, `"5m"` is five
months.

`NAME.open`, `high`, `low`, `close`, `volume`, `hl2`, `hlc3`, `ohlc4` and `time` are series. On each
bar of the chart they read the latest bar of the history that has closed when that bar closes, so
`NAME.close[1]` is what `NAME.close` was on the chart bar before. The latest chart bar is still
forming and reads the newest bar of the history, but of a longer interval the latest that has closed
by that chart bar's open, unless the study's Wait for interval close input is off. A field is `na`
where there is no such bar, and on every bar while the chart has not supplied the history.

A field given to a streaming helper, as in `sma(day.close, 2)`, or two fields of one history given
to a crossing run the helper over the bars of that history, one input a bar, also bars on which the
call did not run, and each chart bar reads the result on the bar that `day.close` reads there: on
an hourly chart, `sma(day.close, 2)` is the mean of the last two daily closes on every hour of a
day. A helper of anything else, such as `day.close - day.open`, a declared series or a crossing of
`day.close` with `close`, runs over the chart's bars. A call reads the same bars on every bar, as it
keeps its length.

A study of a script with `bars` reads prices alone in its input `source`, since the chart supplies a
study either histories or another study's output. `Script::check` calculates without other
histories. Histories the studies it calls request are requested the same way and count against the
memory limit with the declared ones.
The lower-interval candles of the volume study calls are requested without a `bars` declaration;
Wait for interval close does not change how those candles are read.

## Strategies

A script that places orders is a strategy: `Script::places_orders` says whether it calls `entry`,
`exit_order`, `exit_relative`, `exit_trailing` or `cancel` without defining a function of that
name, and such a script needs no plot. `Script::strategy` gives a `ScriptStrategy`, an
`egui_charts::strategies::Strategy` with the script's inputs, which `Backtest::run`, the strategy
tester and live runs take like any other, and which a host registers in a `StrategyFactory` under
the name it saves the script by:

```rust
use egui_charts::model::{Bar, Timeframe};
use egui_charts::strategies::Backtest;
use egui_charts::studies::IndicatorFactory;
use egui_charts_scripting::Script;

let source = r#"
    // Long while the close rises, flat once it falls.
    if close > close[1] && position() == 0.0 {
        entry("Long", "long", #{ qty: 10 });
    } else if close < close[1] && position() > 0.0 {
        exit_order("Close");
    }
"#;
let script = Script::compile("Momentum", source, &IndicatorFactory::new())?;
assert!(script.places_orders());

let bars: Vec<Bar> = [100.0, 101.0, 103.0, 102.0, 101.0]
    .into_iter()
    .enumerate()
    .map(|(i, close)| {
        let time = chrono::DateTime::from_timestamp(i as i64 * 60, 0).unwrap();
        Bar::new(time, close, close, close, close, 0.0)
    })
    .collect();
let backtest = Backtest::new("Momentum", "SAMPLE", Timeframe::Min1, 10_000.0);
let report = backtest.run(&mut script.strategy(), &bars, &[]);
// Bought at the next open after the rise to 101, sold at the next open after the fall to 102.
assert_eq!(report.trades.len(), 1);
assert_eq!(report.trades[0].entry_price, 103.0);
assert_eq!(report.trades[0].exit.as_ref().map(|exit| exit.profit), Some(-20.0));
# Ok::<(), Box<dyn std::error::Error>>(())
```

The orders are functions, so their names stay free for a script's own variables and inputs:

- `entry(id, side)` and `entry(id, side, options)` place an entry, `side` being `"long"` or
  `"short"`. `options` is a map of `qty`, the quantity, `limit`, a limit price, and `stop`, a stop
  price, each optional: with neither price the entry is at market, with both a stop-limit order,
  and without `qty` it takes the backtest's order size.
- `exit_order(id)` and `exit_order(id, options)` place an exit, of the whole position at market by
  default; `options` is a map of `qty`, the quantity to close, `profit`, a take-profit price, and
  `loss`, a stop-loss price. Rhai's own `exit` ends the script.
- `exit_relative(id, side, profit, loss)` closes the position on `side` at the distances `profit`
  and `loss` from its average entry price; `exit_relative(id, side, profit, loss, options)` takes
  the text options below.
- `exit_trailing(id, side, activation, offset)` closes the position on `side` with a stop that
  trails `offset` behind the best price once the price has moved `activation` in its favour from
  the average entry price, and `exit_trailing(id, side, activation, offset, loss)` adds a fixed
  stop at the distance `loss`; the stop the price reaches first closes the position. Both fill
  and slip as stops, as `StrategyContext::exit_trailing` does. `activation` takes 0 or more,
  `offset` and `loss` more than 0. Both forms take the text options below as a last argument.
- `cancel(id)` cancels the working order `id`.

Every call with options also takes `comment`, the text the order's fills carry, and
`alert_message`, the message an alert on its fills shows when it has none of its own, each a
string and optional, as in `entry("Long", "long", #{ qty: 10, comment: "Breakout", alert_message:
"Bought {{ticker}}" })`. A fill alert reads them in its `{{comment}}` and `{{alert_message}}`
placeholders; placing an order again with only other texts keeps it working with the new texts.

An option key outside a call's list, a number option that is not a number, an int or a series, a
text option that is not a string, a side other than `"long"` and `"short"`, and a distance of `exit_trailing` outside its bounds or
infinite are runtime errors at the call. The backtester's rules apply to what is placed: an order
with the id of a working order replaces it, and one with a missing or infinite price or quantity
is ignored, so an entry at `#{ limit: sma(close, 20) }` waits out the average's first bars.
Orders placed before the backtest's start time are ignored.

`position()`, `equity()`, `price()` and `after_fill()` read the decision: the open position,
positive long, negative short and 0 flat, the account's equity, the close of the bar decided on or
the fill price right after a fill, and whether the decision follows a fill.

Each decision runs the script on the bar that just closed, with the bars before it as its history,
and places its order calls in the order it made them. With fill recalculation, the decision right
after a fill runs the whole script on that bar again from the state before it, and so does every
later decision on the bar; the last one sets the states the next bar starts from. A script that
skips its orders after a fill updates its states above `if !after_fill()`, not below it.

A runtime error or a limit ends the strategy's orders and alerts from its bar until the next run:
its working orders are cancelled, so none fills on a later bar or live update, and the run's report
is withheld with the error as the reason, as `StrategyReport::unavailable` says, so a report never
reads as complete when its strategy stopped; `Script::last_error` has it at its line, column and
bar. `Limits::bar` bounds each decision as it bounds a study's bar, `Limits::full` the time of a
run's decisions together and of each live update's, and `Limits::memory` the bars and values the
script holds. Natively a strategy runs its script on a thread of its own, on the web on the
caller's. A decision blocks the caller: the strategy asks a cooperative run, such as the strategy
tester's, to yield after 4 ms of decisions, so a slow script keeps the window responsive.

A strategy script cannot read other histories: the strategy tester refuses one that declares
`bars`, and `Backtest::run` gives such a script `na` for their fields. A study of a strategy script,
from `Script::study`, checks its orders and ignores them, and its readings are those of a flat
account: 0, `na`, `na` and false.

## Alerts

`alert(name, condition)` declares an alert condition of the study a script builds, named `name`,
which the chart's alert dialog offers as a condition of the study, beside its plots.
`alert(name, condition, message)` also gives the condition the message an alert on it starts
with: choosing the condition in the alert dialog fills it in, and its placeholders, such as
`{{ticker}}` and `{{close}}`, are filled in when the alert fires.
`raise_alert(message)` raises one more condition with a message the script builds as it runs, and
`raise_alert(message, frequency)` also says how often an alert on its calls fires.

```rust
use egui_charts::model::Bar;
use egui_charts::studies::{Calculation, Indicator, IndicatorFactory};
use egui_charts_scripting::Script;

let source = r#"
    if close > open { raise_alert("Up to " + close); }
    alert("Close above open", close > open, "{{ticker}} closed above its open at {{close}}");
    plot("Close", close);
"#;
let script = Script::compile("Rising bars", source, &IndicatorFactory::new())?;
let bars: Vec<Bar> = [(1.0, 2.0), (2.0, 1.0), (1.0, 1.0)]
    .into_iter()
    .enumerate()
    .map(|(i, (open, close))| {
        let time = chrono::DateTime::from_timestamp(i as i64 * 60, 0).unwrap();
        Bar::new(time, open, open.max(close), open.min(close), close, 1.0)
    })
    .collect();
let mut study = script.study();
study.calculate(&bars);
while matches!(study.calculation(), Some(Calculation::Running(_))) {
    study.update(&bars, bars.len());
}
assert_eq!(study.alert_conditions(), ["Close above open", "Any raise_alert call"]);
assert_eq!(
    study.alert_condition_message(0).as_deref(),
    Some("{{ticker}} closed above its open at {{close}}")
);
// Open 1, close 2; open 2, close 1; open and close 1.
assert_eq!(study.alert_condition(0, 0), Some(true));
assert_eq!(study.alert_condition(0, 1), Some(false));
assert_eq!(study.alert_condition(0, 2), Some(false));
assert_eq!(study.alert_message(1, 0), Some("Up to 2.0"));
assert_eq!(study.alert_message(1, 1), None);
# Ok::<(), Box<dyn std::error::Error>>(())
```

The name and the message are read when the script compiles. The name is a string in double quotes
written in the call, without escapes and not empty. The message is such a string or a raw string
such as `#"{"close": {{close}}}"#`, which keeps quotes and line breaks as written; it is not empty
and has at most 4000 characters, and it is shown as written, not translated. Anything else, such
as a variable or a string in single quotes, is refused at its line and column. A script declares
at most 32 names, and `condition` is true or false: a number, a series or `na` is a runtime error
at the call.

Calls with the same name are one condition, which holds on a bar when the last of them to run on
the bar gives true; on a bar where none runs, such as inside an `if` not taken, the condition is
undecided and an alert counts it as not holding. A comparison with a missing value is false, so
during a helper's first bars `close > sma(close, 20)` is false. Conditions are numbered by the
first appearance of their name in the script, and a saved alert knows its condition by that
number: add new alerts after the existing ones. Calls of one name may each give its message or
leave it out, but not give two different ones. Adding a message to a call changes no number. On
the forming bar a condition follows each update, so an alert set to fire once per bar may fire
while the bar forms; choose "Once per bar close" to read closed bars only.

The calls of `raise_alert` raise one condition, "Any raise_alert call", which holds on a bar where a
call runs and is undecided on the others, like a declared condition on a bar where no call runs. Its
`message` is any string, so the script can build it from the bar's values: a series is written as
its value on the bar, as a number is, so `"Up to " + close` reads `Up to 2.0` on a bar that closes
at 2, and a missing value reads `NaN`. A bar carries the messages of its calls in the order they
ran, one per line, and an empty message still raises the condition. On the forming bar the message
is that of the latest update, a bar that fails with a runtime error carries none, and the messages
count against the memory limit with the drawings. An alert on the condition that `AlertEvaluator`
evaluates delivers the message of the bar it fires on when its own message is empty, and otherwise
reads it in its `{{alert_message}}` placeholder; alerts on the declared conditions read none of it.

The raised condition comes after the declared ones wherever the calls are in the script, so adding
calls of `raise_alert` to a script keeps the numbers of its saved alerts. Because it always comes
last, a new `alert` declared in a script that already raises takes its number, and a saved alert on
the raised condition then watches the new declared one; set such an alert again. The condition
exists only when the script calls `raise_alert(...)` as a function and defines no function of that
name, which its calls would reach instead; otherwise a call as a method, as `"x".raise_alert()`, or
through a function pointer is a runtime error. A message that is no string is a runtime error at the
call. A script that calls `raise_alert` cannot also declare an alert named "Any raise_alert call"; a
script without such a call may, but adding one is refused at the declared name until that alert is
renamed.

The frequency is `"once_per_bar"`, the default, `"all"` or `"once_per_bar_close"`. Like a declared
alert's name, it is read when the script compiles: a string in double quotes written in the call,
without escapes. All calls of a script give one frequency, a call without one counting as
`"once_per_bar"`, because they raise one condition, which an alert watches at one frequency; a call
that gives another is refused at its line and column. An alert created on the raised condition in
the alert dialog or the Quick alert form starts at "Once per bar", "Every time" or "Once per bar
close" to match, as `Indicator::alert_condition_frequency` gives it, and the user can still change
it; a saved alert keeps the frequency it was saved with.

`alert` is a function, so the name stays free for a script's own variables, inputs and keys, and a
script that defines its own function `alert` calls it and declares no condition. Alerts do not
count as plots: a study script still needs one.

In a strategy, each declared condition that holds on the bar a decision runs on raises a strategy alert with
its declared message, or its name when it declares none, through `StrategyContext::alert` with
`StrategyAlertFrequency::OncePerBar`: a live run's `Backtest::new_alerts` returns it beside the run's
fills, and an alert on the strategy whose
events include alert calls, as they do by default, delivers it, also on a bar where the strategy
places no order. Each message alerts at most once per bar, at the first decision that holds it, so
with recalculation on every update a condition that holds while the bar forms alerts at that
update's price, even if it no longer holds at the close. A decision that stops at a runtime error or
a limit raises none, nor does any later bar of the run, and, as for any strategy, historical runs
such as `Backtest::run` and bars before the start time raise none.

In a strategy, the `raise_alert` calls of the bar a decision runs on raise one strategy alert after
the declared conditions, with their messages one per line, through `StrategyContext::alert`. Once
per bar it alerts at the first decision of the bar whose calls run, whatever their text, so with
recalculation on every update a message built from the forming close, as `"Close " + close`,
alerts once with the close of that update. With `"all"` every decision whose calls run alerts,
with `StrategyAlertFrequency::EveryCall`, and with `"once_per_bar_close"` only the decision of the
closed bar. An empty message raises nothing, and the earlier bars a
decision runs again raise nothing, as they place no orders. A strategy keeps no message after its
decision, so the messages do not count against the memory limit; instead the messages of one bar
take at most 10,000 bytes together, and a call past that is a runtime error. As for declared
conditions, a decision that stops at a runtime error or a limit raises none, and historical runs
and bars before the start time raise none.

## Colours and drawings

A colour is a value of its own: `rgb(r, g, b)`, each part from 0 to 255, `rgba(r, g, b, alpha)`,
with an opacity from 0, transparent, to 1, opaque, or a `color` input. A part outside its range is
held to it and rounded, so `rgb(300, -5, 12.6)` is `rgb(255, 0, 13)`, and a missing part gives
`na`, no colour. Where a colour is taken, the strings `"#RRGGBB"` and `"#RRGGBBAA"` stand for one
too. Written as text, as in `"" + c`, a colour is `#RRGGBBAA`.

`color = EXPR` in a `plot` colours the plot on each bar where the statement runs. The expression
gives a colour, a hex string or `na`; anything else is a runtime error at the expression. A bar
whose colour is `na` keeps the plot's own colour, the one the settings dialog edits, and a
`"bar_color"` or `"background_color"` plot paints nothing there. As for the value, the last store on
a bar wins, its colour included:

```rust
use egui_charts::model::Bar;
use egui_charts::studies::{Calculation, Indicator, IndicatorFactory};
use egui_charts_scripting::Script;

let source = r##"
    display(overlay = true);
    plot("Close", close, color = if close > open { "#26A69A" } else { na });
    plot("Marks", na, color = "#FF6D00");
    if close < open { label("Marks", bar_index, high, "Down"); }
"##;
let script = Script::compile("Falls", source, &IndicatorFactory::new())?;
let bars: Vec<Bar> = [(1.0, 2.0), (2.0, 1.0), (1.0, 1.0)]
    .into_iter()
    .enumerate()
    .map(|(i, (open, close))| {
        let time = chrono::DateTime::from_timestamp(i as i64 * 60, 0).unwrap();
        Bar::new(time, open, open.max(close), open.min(close), close, 1.0)
    })
    .collect();
let mut study = script.study();
study.calculate(&bars);
while matches!(study.calculation(), Some(Calculation::Running(_))) {
    study.update(&bars, bars.len());
}
// Open 1, close 2 rises; open 2, close 1 falls; open and close 1 is neither.
assert_eq!(study.plot_color(0, 0), Some(ecolor::Color32::from_rgb(0x26, 0xA6, 0x9A)));
assert_eq!(study.plot_color(0, 1), None);
let labels = study.labels();
assert_eq!(labels.len(), 1);
assert_eq!((labels[0].bar, labels[0].price, labels[0].text.as_str()), (1, 2.0, "Down"));
# Ok::<(), Box<dyn std::error::Error>>(())
```

Four helpers draw on the chart:

- `label(plot, bar, price, text)` writes `text` above `price` on `bar`, and
  `label(plot, bar, price, text, placement)` places it `"above"`, `"below"`, `"above_left"` or
  `"above_right"` of that point.
- `segment(plot, bar1, price1, bar2, price2)` draws a straight line between two points, in the
  prices of the main series, also for a study in a pane of its own.
- `zone(plot, bar1, bar2, top, bottom)` shades the band between two prices from the middle of one
  bar to the middle of the other, its edges in the plot's colour and its inside at 15% of it; one
  bar gives a band without width.
- `marker(bar, price, direction)` puts a triangle pointing `"up"` or `"down"` at the point, in the
  theme's colours for up and down, while any plot of the study is visible.

`plot` is the title of a plot the script declares, a string in double quotes written in the call,
without escapes, which is checked when the script compiles. The drawing takes that plot's colour,
width and pattern, and shows while the plot is visible. A plot of `na` with a colour draws no line,
so two of them give labels in two colours:

```text
plot("Rises", na, color = "#26A69A");
plot("Falls", na, color = "#EF5350");
if close > open { label("Rises", bar_index, high, "Up"); }
if close < open { label("Falls", bar_index, low, "Down", "below"); }
```

A bar is a bar number, such as `bar_index - 2`: a whole number from 0 to 10000 bars after the bar
calculated, so a drawing may stand right of the last bar. A missing bar or price draws nothing.
Every drawing belongs to the bar whose run made it: a bar run again, such as the forming bar on each
update, replaces its drawings, and a runtime error drops those of its bar and of the bars after
it. Drawings count against the memory limit, see [Limits](#limits). A strategy script checks its
drawing calls and draws nothing.

The chart's own inputs move or recalculate plots only, so a script that draws offers fewer of
them: one that calls `label` or `segment` offers no Symbol, Interval or Wait for interval close,
and one that calls any of the four offers no Offset, unless it has an input with id `source`,
whose Offset moves its plots and colours but not its drawings. The calls are read when the script
compiles, beside its declarations. The helpers are functions, so the names stay free for a script's
own variables and keys, and a script that defines its own function `label` calls it and draws no
label.

## Helpers

Every helper takes numbers, ints and series where a number is expected, and the math helpers give
`na` for a missing argument. The [reference](#reference-and-completion) lists each helper with what
it gives, in eight groups: missing values, such as `is_na(x)` and `nz(x)`; math; streaming
helpers, such as `sma(x, n)` and `crossover(a, b)`; the time helpers, which read a time in UTC; the
[orders](#strategies) of strategies with their readings; [alerts](#alerts); and
[colours and drawings](#colours-and-drawings).

A streaming helper keeps its own history, which belongs to its call: two calls of `sma` keep
two windows, and a call that does not run on a bar sees `na` there. Its length must stay the same
from bar to bar at one call; a length below 1 counts as 1, except for `change`, and a negative
length is an error. On every bar it gives exactly what the function of the same name in
`egui_charts::studies::helpers` gives for the whole series up to that bar, with `ema` following
`helpers::ema_sma`. The script's `ema(x, n)` starts at the mean of its first `n` finite inputs,
with `na` before then. A missing input gives `na` on its bar and leaves the average unchanged,
as in the native EMA and MACD studies.

## Reference and completion

`Reference` lists the declarations with their limits and named options, input kinds, price series,
crate helpers, language keywords and callable registry studies with their inputs and outputs.
`entries`, `to_markdown` and `to_json` describe the same document-independent names. Rhai standard
functions can execute in scripts, but their engine-generated listing and completion remain pending.

`complete` also reads declarations before the cursor: `LocalInput` for input names, `State` for
persistent state, `Series` for declared series, `History` for bars, `Variable` for local variables,
constants and function parameters, and `Function` for named functions. Variables follow block scope;
a function body sees its parameters and locals rather than outer variables or custom declarations.
A local variable is offered after its initializer ends. Matching locals are sorted by name before
static entries, with one suggestion per name and the nearest binding taking precedence.

The cursor is a byte offset, clamped to the text and moved back to a UTF-8 boundary. Completion
ignores text after it, comments and ordinary strings. It offers `Keyword` entries in expressions,
input kinds after `input NAME =`, study names inside `study("`, and the innermost study call's input
ids and output titles after `output = "`. In a named argument slot, `Argument` entries offer `color`,
`style` and `offset` for `plot`, `color` and `inverted` for `fill`, and `overlay`, `format` and `scale`
for `display`, excluding options already assigned in that call. Suggestions insert only their name,
without assignment punctuation. Member completion and type inference are not provided.

Migration: JSON format 1 retains its keys and now includes `keyword` entries and nested `argument`
items. Consumers that validate kind strings must accept these values. The local kinds above occur
only in completion results; persisted scripts and study settings keep their existing behavior.

```rust
use egui_charts::studies::IndicatorFactory;
use egui_charts_scripting::Reference;

let reference = Reference::new(&IndicatorFactory::new());
let text = "let strength = study(\"RSI\", per";
let names: Vec<_> = reference
    .complete(text, text.len())
    .into_iter()
    .map(|entry| entry.name)
    .collect();
assert_eq!(names, ["period"]);
```

```rust
use egui_charts::studies::IndicatorFactory;
use egui_charts_scripting::{EntryKind, Reference};

let reference = Reference::new(&IndicatorFactory::new());
let text = "let zz_local = close; plot(\"x\", zz_lo";
let entries = reference.complete(text, text.len());
assert_eq!(entries.len(), 1);
assert_eq!(entries[0].name, "zz_local");
assert_eq!(entries[0].kind, EntryKind::Variable);
```

`cargo run --example scripting -- --reference`, from `crates/scripting`, prints the reference for
the built-in studies.

## Errors

`Script::compile` refuses a script with its first error at a one-based line and character
column: a syntax error, a wrong declaration, a name the script does not declare, a study, one of its
inputs or, in a `study` call that gives no input, an output that does not exist, or a call to a
function or method that neither the script, the helpers nor Rhai's standard package defines, also
in a branch no bar takes. A method may be a function a map holds, so a method name the script also
writes outside a call, as a key, another name or a whole string, passes. The arguments of a call,
the values of a study's inputs and the function `Fn("name")` names are checked when they run. A
runtime error, such as a type mismatch or a negative history offset, stops the bar it happens on:
the bars before keep their values, the later ones are missing, and `Script::last_error` reports the
error with its line, column and bar. A host checks a script on the chart's bars before it replaces
a study, with `Script::check`, or with the new study itself, which it calculates off the chart until
its calculation is done.

## Editors

`tokens` classifies the keywords, declarations, built-in names, numbers, strings and comments of a
text by byte range, for an editor to colour, with the scanner the compile check uses, so both agree
on what is a string or a comment. `ScriptError::span` turns an error's line and column into the byte
range it points at, the name or number there or a single character, for an editor to underline:

```rust
use egui_charts::studies::IndicatorFactory;
use egui_charts_scripting::{Script, TokenClass, tokens};

let text = "plot(\"x\", close); // c";
let classes: Vec<_> = tokens(text)
    .into_iter()
    .map(|(range, class)| (&text[range], class))
    .collect();
assert_eq!(
    classes,
    [
        ("plot", TokenClass::Declaration),
        ("\"x\"", TokenClass::Text),
        ("close", TokenClass::Builtin),
        ("// c", TokenClass::Comment),
    ]
);
let text = "plot(\"x\", clse);";
let error = Script::compile("Close", text, &IndicatorFactory::new()).unwrap_err();
assert_eq!(&text[error.span(text)], "clse");
```

`Script::with_profiling(true)` makes the studies of a script record, for each line, the runtime
operations on it and the time they took: the streaming and crossing helpers, history reads with
`x[n]`, the fields of other histories and the `series`, `plot` and `study` statements, each charged
the time since the one before, so arithmetic and the other helpers count towards the next of them.
`Script::profile` returns what the last full recalculation of any of its studies on bars recorded
when it ended without an error or a limit; an update by a new bar leaves it as it was, and so does a
study calculated on no bars.

## Limits

A script study never calculates on the UI thread: natively each study has a worker thread, and on
the web, which has no threads, each call runs whole bars for 4 ms. The chart keeps drawing the
previous values meanwhile, and the legend shows the progress, then the last compute time, with a
slow notice from one second on. A live tick recalculates only the newest bar. The studies a script
calls count against its time limits but are not interrupted: a bar may pass its limit, and a call on
the web its 4 ms, by the calculation of one study, which costs the same on the chart.

`Limits`, set with `Script::with_limits`, bound each study's runs: by default 500 ms for one bar,
60 s for a full recompute and 256 MiB for the study's buffers, its drawings and its script's values.
The buffers include the lines of every study called, with a copy of the one read, and the bars of
other histories, but not what a called study keeps for itself. A helper or a study over another
history counts the bars of that history. Values count with the room they hold,
not their length: those the states keep, after each bar, and inside a bar the variables in scope at
a variable read, with what the last count found in each call waiting on the running one. The first
read in a call counts all its variables, its arguments among them, a later read the variables bound
since the last count, and the first read after every 256 operations all the variables in scope
again. A run that passes a limit keeps none of its bars: the study keeps its previous values,
colours and drawings, and the legend and `Script::last_error` say which limit stopped it and where.
It runs again when its inputs change or its bars change from the first one on. Whether a run close
to a limit finishes depends on the machine and its load. A script with long logic on every bar
costs time on every bar, as [Performance](#performance) shows.

`Limits` may gain fields, so a host starts from the defaults and sets the limits it changes:

```rust
use egui_charts::studies::IndicatorFactory;
use egui_charts_scripting::{Limits, Script};
use std::time::Duration;

let mut limits = Limits::default();
limits.bar = Duration::from_millis(100);
let script = Script::compile("Close", "plot(\"Close\", close);", &IndicatorFactory::new())?
    .with_limits(limits);
# Ok::<(), Box<dyn std::error::Error>>(())
```

The size of what a script builds is limited too: strings to 10,000 bytes, arrays to 10,000 items
and maps to 1,000 entries, counting those of the arrays and maps nested in them, 256 variables in
scope, 64 functions and calls 32 deep. A value is held to these sizes where it is built, assigned
with an operator or returned by a function, and at each count of the variables, which catches one
grown by index, as in `a[i] = b`. Natively scripts run on threads of 32 MiB, and the deepest value
these limits admit, built and compared in the deepest call, needs under 16 MiB of it in a debug
build. On the web they run on the page's thread, whose stack is 1 MiB in a wasm32 build with the
default linker settings, so there arrays hold up to 200 items, maps 50 entries and calls go 6
deep; the deepest value in the deepest call needs under 900 KiB there in a debug build, measured in
Chrome and Firefox.

The memory limit guards against runaway growth in ordinary scripts, such as a state that grows on
every bar or a buffer built in a loop, and is not a bound against a hostile script. Inside a bar it
does not count a value no variable holds, such as the arguments of a call while they are evaluated
or the results `map` collects, nor what a waiting call assigned to its variables or added to their
values after its last count. A call that has read no variable yet is not counted, and until the next
count of all the variables in scope, a variable bound where a block released another, with no
variable read between, counts as the released one, and a call that runs right after another at the
same depth, with nothing read between them, may count as holding what the other held. So what one
bar allocates has no fixed ceiling: it grows with the shape of the script until the time limit stops
the bar. For example, in a release build under the default limits, 250 copies of a 10 MB map passed
to one call reached about 2.4 GiB before the time limit stopped the bar, after 981 ms. The clock is
read every 256 operations and one operation may copy a large value, so a bar may also run past its
time limit, by up to about a second as measured. An allocation that fails ends the process natively
and the WebAssembly module on the web. A host that runs scripts it does not trust caps the memory of
the process or worker they run in.

A script has no `import`, no `eval`, no clock and no output: it reaches nothing outside itself.

## Performance

A study a script reads with `study` is computed natively over the whole series, and
`benches/scripting.rs` holds a script whose work is the built-in studies it reads to a full
calculation of 100,000 bars in under 100 ms and one new bar in under 0.1 ms:
`cargo bench --bench scripting` prints the times below and fails when such a script misses either.
A script that reads a study or one line of a study meets both, in about 50 ms and 60 µs. One that
reads a study whose source is another study calculates in full in 70 ms but takes 1.8 ms for one
new bar, as on every update that study rebuilds all the bars it reads, with the source as their
price. In a release build on an Intel Core i7-10700KF, the fastest of 9 full calculations and the
median of 501 updates by one new bar:

| Study | Full calculation | One new bar |
| --- | ---: | ---: |
| RSI read with `study` | 50.1 ms | 63.6 µs |
| BB Lower read with `study` | 54.7 ms | 57.6 µs |
| RSI of an EMA read with `study` | 69.8 ms | 1,815.8 µs |
| Native RSI | 1.52 ms | 0.1 µs |
| Native Bollinger bands | 8.39 ms | 0.1 µs |
| RSI restated in a script | 834.9 ms | 15.7 µs |

Most of the time of a script that reads a study is the script running its lines once a bar, not the
study. A study restated in a script's own lines, as the Relative strength example restates RSI,
runs all of them on every bar: it recalculates in full in several hundred milliseconds, off the UI
thread, and still takes under 0.1 ms for one new bar. Times depend on the machine and its load.
