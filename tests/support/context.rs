use super::App;

/// The context bar's description, if it shows.
pub async fn context_bar(app: &App) -> Option<String> {
    app.descriptions().await.into_iter().find(|d| d.starts_with("Context: "))
}

/// "2.9K" as tokens (K and M in 1024s, as 976.6K is a 1M window).
pub fn tokens(text: &str) -> Option<f64> {
    let (number, scale) = match text.chars().last()? {
        'K' => (&text[..text.len() - 1], 1024.0),
        'M' => (&text[..text.len() - 1], 1024.0 * 1024.0),
        _ => (text, 1.0),
    };
    number.replace(',', "").parse::<f64>().ok().map(|n| n * scale)
}

/// The (used, window) the bar's "Context: <used> of <window> tokens" gives.
pub fn bar_tokens(bar: &str) -> Option<(f64, f64)> {
    let mut parts = bar.strip_prefix("Context: ")?.split(" of ");
    Some((tokens(parts.next()?.trim())?, tokens(parts.next()?.split_whitespace().next()?)?))
}

/// The window the context bar's "Context: <used> of <window> tokens" gives.
pub fn window_of(bar: &str) -> Option<f64> {
    tokens(bar.strip_prefix("Context: ")?.split(" of ").nth(1)?.split_whitespace().next()?)
}

/// Whether [shown] is [want] as the bar rounds it (a tenth of a K or M).
pub fn near(shown: f64, want: f64) -> bool {
    (shown - want).abs() <= 0.06 * 1024.0 * if want >= 1024.0 * 1024.0 { 1024.0 } else { 1.0 } + 1.0
}
