//! Words and numbers meetings are shown with, after the helpers at the end
//! of MeetingController.swift and MeetingComponents.swift.

/// An error from the core as a sentence: its messages start in lower case.
pub fn sentence(text: &str) -> String {
    let mut chars = text.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn starts_errors_with_a_capital() {
        assert_eq!(sentence("a meeting is already being recorded"), "A meeting is already being recorded");
        assert_eq!(sentence("Still loading"), "Still loading");
        assert_eq!(sentence(""), "");
    }
}
