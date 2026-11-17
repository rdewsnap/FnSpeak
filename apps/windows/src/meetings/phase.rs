// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

//! Where a meeting is, as MeetingController.Phase has it, and the moves
//! between phases. Kept apart from the tray so the rules are tested on
//! every platform.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    Idle,
    /// The dock is asking for a title before recording.
    Setup,
    Starting,
    Recording,
    /// Stopped: transcribing what's left and writing the summary.
    Processing,
}

/// What "Start a meeting" does from where things are.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Start {
    /// Something is already under way: show it.
    ShowDock,
    /// Ask for a title in the dock first.
    AskTitle,
    Begin,
}

/// The tray menu's meeting item, as addMenuItems has it on the Mac.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MenuItem {
    Start,
    Stop,
    /// Grayed while the summary is written.
    Summarizing,
    /// Setting up or starting: the item brings the dock out.
    ShowDock,
}

impl Phase {
    pub fn as_str(self) -> &'static str {
        match self {
            Phase::Idle => "idle",
            Phase::Setup => "setup",
            Phase::Starting => "starting",
            Phase::Recording => "recording",
            Phase::Processing => "processing",
        }
    }

    /// Asked to start, with a title or not. A title (from a link) starts
    /// straight away, without asking.
    pub fn start(self, ask_title: bool, has_title: bool) -> Start {
        match self {
            Phase::Idle if ask_title && !has_title => Start::AskTitle,
            Phase::Idle => Start::Begin,
            // The dock's Start recording, after it asked.
            Phase::Setup => Start::Begin,
            _ => Start::ShowDock,
        }
    }

    /// Recording can begin from here.
    pub fn can_begin(self) -> bool {
        matches!(self, Phase::Idle | Phase::Setup)
    }

    pub fn menu_item(self) -> MenuItem {
        match self {
            Phase::Idle => MenuItem::Start,
            Phase::Recording => MenuItem::Stop,
            Phase::Processing => MenuItem::Summarizing,
            Phase::Setup | Phase::Starting => MenuItem::ShowDock,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn starting_asks_for_a_title_only_when_set_to_and_none_was_given() {
        assert_eq!(Phase::Idle.start(true, false), Start::AskTitle);
        assert_eq!(Phase::Idle.start(true, true), Start::Begin);
        assert_eq!(Phase::Idle.start(false, false), Start::Begin);
        assert_eq!(Phase::Setup.start(true, true), Start::Begin);
        for busy in [Phase::Starting, Phase::Recording, Phase::Processing] {
            assert_eq!(busy.start(false, true), Start::ShowDock);
            assert!(!busy.can_begin());
        }
        assert!(Phase::Idle.can_begin() && Phase::Setup.can_begin());
    }

    #[test]
    fn the_menu_follows_the_phase() {
        assert_eq!(Phase::Idle.menu_item(), MenuItem::Start);
        assert_eq!(Phase::Recording.menu_item(), MenuItem::Stop);
        assert_eq!(Phase::Processing.menu_item(), MenuItem::Summarizing);
        assert_eq!(Phase::Setup.menu_item(), MenuItem::ShowDock);
        assert_eq!(Phase::Starting.menu_item(), MenuItem::ShowDock);
    }
}
