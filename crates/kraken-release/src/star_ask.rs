// Other crates' tests `include!` this file by path: keep it self-contained (no
// `use` or `crate::` paths) and keep it at this path.

/// Whether `text` asks for a GitHub star: the word in any inflection, or the
/// emoji.
pub(crate) fn asks_for_a_star(text: &str) -> bool {
    text.contains(['⭐', '🌟'])
        || text.split(|c: char| !c.is_ascii_alphabetic()).any(|word| {
            matches!(
                word.to_ascii_lowercase().as_str(),
                "star" | "stars" | "starred" | "starring"
            )
        })
}
