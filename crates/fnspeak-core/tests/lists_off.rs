// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

//! "Automatic lists" off, through the whole pipeline. One test in a file of
//! its own: the setting is for the whole process.

use fnspeak_core::cleanup::{Cleaner, CleanupError, CleanupRequest};
use fnspeak_core::context::Style;
use fnspeak_core::stt::FixedTranscript;
use fnspeak_core::style_rules::set_automatic_lists;
use fnspeak_core::vocab::VocabIndex;
use fnspeak_core::{CleanupMode, DictationContext, Pipeline};

struct Lister(&'static str);

impl Cleaner for Lister {
    fn name(&self) -> String {
        "lister".into()
    }
    fn clean(&mut self, _req: &CleanupRequest<'_>) -> Result<String, CleanupError> {
        Ok(self.0.into())
    }
}

fn typed(said: &str, model: &'static str, style: Style) -> String {
    let vocab = VocabIndex::in_memory().unwrap();
    let mut p = Pipeline::new(Box::new(FixedTranscript(String::new())), vocab, CleanupMode::Cloud).with_cleaner(Box::new(Lister(model)));
    p.always_model = true;
    let result = p.clean(said, &DictationContext { style: Some(style), ..Default::default() }).unwrap();
    assert_eq!(result.cleaner.as_deref(), Some("lister"), "{:?}", result.fallback_reason);
    result.text
}

#[test]
fn a_list_the_model_made_is_typed_as_a_sentence() {
    let (said, list) = ("Um, grocery list, apples, oranges, and chicken.", "Grocery list:\n- Apples\n- Oranges\n- Chicken");
    assert_eq!(typed(said, list, Style::Professional), list, "on, the list stays");

    set_automatic_lists(false);
    let sentence = "Grocery list, apples, oranges, and chicken.";
    assert_eq!(typed(said, list, Style::Professional), sentence);
    assert_eq!(typed(said, list, Style::Email), sentence);
    assert_eq!(typed(said, list, Style::Casual), sentence.trim_end_matches('.'));
    assert_eq!(typed(said, list, Style::Notes), sentence.trim_end_matches('.'));
    let counted = "First, write the tests. Second, run them.";
    assert!(!typed(counted, "1. Write the tests\n2. Run them", Style::Notes).contains('\n'));
    let asked = typed("Groceries. Bullet point milk, bullet point eggs.", "Groceries:\n- Milk\n- Eggs", Style::Notes);
    assert_eq!(asked, "Groceries:\n- Milk\n- Eggs");
}
