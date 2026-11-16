//! The app-knowledge table: what was said, where, and what should be typed.
//!
//! Every row runs through the real pipeline with the cleanup model off, so
//! it shows what the rule stage does on its own. The second half is ordinary
//! speech that has to come out exactly as it went in.

use fnspeak_core::stt::FixedTranscript;
use fnspeak_core::vocab::VocabIndex;
use fnspeak_core::{CleanupMode, DictationContext, Pipeline};

const TERMINAL: &str = "com.apple.Terminal";
const GHOSTTY: &str = "com.mitchellh.ghostty";
const CLAUDE: &str = "com.anthropic.claudefordesktop";
const VSCODE: &str = "com.microsoft.VSCode";
const SLACK: &str = "com.tinyspeck.slackmacgap";
const MAIL: &str = "com.apple.mail";
const NOTES: &str = "com.apple.Notes";
const NOTION: &str = "notion.id";
const NUMBERS: &str = "com.apple.iWork.Numbers";
const FIGMA: &str = "com.figma.Desktop";
const LINEAR: &str = "com.linear";
const CHATGPT: &str = "com.openai.chat";
const CHROME: &str = "com.google.Chrome";
const UNKNOWN: &str = "com.example.somewhere";

/// Where the dictation lands: the app, then anything else that matters.
#[derive(Clone, Copy)]
struct At {
    app: &'static str,
    title: &'static str,
    url: &'static str,
    before: &'static str,
}

const fn app(app: &'static str) -> At {
    At { app, title: "", url: "", before: "" }
}
const fn titled(app: &'static str, title: &'static str) -> At {
    At { app, title, url: "", before: "" }
}
const fn page(url: &'static str) -> At {
    At { app: CHROME, title: "", url, before: "" }
}
const fn after(app: &'static str, before: &'static str) -> At {
    At { app, title: "", url: "", before }
}

/// (where, what the speech model wrote, what gets typed)
const CONVERTS: &[(At, &str, &str)] = &[
    // Coding agents: a message that opens with "slash".
    (titled(GHOSTTY, "✳ Claude Code"), "Slash goal clear.", "/goal clear"),
    (app(CLAUDE), "slash goal clear", "/goal clear"),
    (app(CLAUDE), "Slash compact.", "/compact"),
    (app(CLAUDE), "Slash model opus", "/model opus"),
    (app(CLAUDE), "Slash code review", "/code-review"),
    (app(CLAUDE), "/goal clear.", "/goal clear"),
    // An unlisted one-word command, where the app takes custom commands.
    (app(CLAUDE), "Slash deploy staging", "/deploy staging"),
    // A plain terminal knows the listed commands too.
    (app(TERMINAL), "Slash goal clear.", "/goal clear"),
    // Command lines: a tool and a subcommand first.
    (app(TERMINAL), "git rebase dash i", "git rebase -i"),
    (app(TERMINAL), "Git rebase dash i main.", "git rebase -i main"),
    (app(TERMINAL), "Git commit dash m fix the login bug.", "git commit -m \"fix the login bug\""),
    (app(TERMINAL), "git push dash dash force with lease", "git push --force-with-lease"),
    (app(TERMINAL), "git commit dash dash amend dash dash no edit", "git commit --amend --no-edit"),
    (app(TERMINAL), "npm install dash dash save dash dev typescript", "npm install --save-dev typescript"),
    (app(TERMINAL), "git log dash dash oneline dash n 5", "git log --oneline -n 5"),
    (app(TERMINAL), "git checkout dash b feature dash login", "git checkout -b feature-login"),
    (app(TERMINAL), "Git status.", "git status"),
    // What the speech engines really wrote for these (from the spoken clips).
    (app(TERMINAL), "Git push dash dash force with lease.", "git push --force-with-lease"),
    (app(TERMINAL), "git commit -m fix the login bug", "git commit -m \"fix the login bug\""),
    (app(TERMINAL), "C D tilde slash projects slash fnspeak.", "cd ~/projects/fnspeak"),
    (app(TERMINAL), "npm install dash dash save dash dev type script.", "npm install --save-dev typescript"),
    (app(NUMBERS), "Equal sum of B2 through B10.", "=SUM(B2:B10)"),
    (app(MAIL), "You can reach me at Sam at Example.com.", "You can reach me at sam@example.com."),
    (app(TERMINAL), "Cargo test dash p fnspeak dash core", "cargo test -p fnspeak-core"),
    (app(TERMINAL), "docker compose up dash d", "docker compose up -d"),
    (app(TERMINAL), "kubectl get pods dash n kube dash system", "kubectl get pods -n kube-system"),
    (app(TERMINAL), "cube control get pods", "kubectl get pods"),
    (app(TERMINAL), "cd tilde slash projects slash fnspeak", "cd ~/projects/fnspeak"),
    (app(TERMINAL), "cd dot dot", "cd .."),
    (app(TERMINAL), "ls dash la", "ls -la"),
    (app(TERMINAL), "cat dot env", "cat .env"),
    (app(TERMINAL), "git add dot", "git add ."),
    (app(TERMINAL), "python main dot py", "python main.py"),
    (app(TERMINAL), "npm install react at latest", "npm install react@latest"),
    (app(TERMINAL), "git log dash dash oneline pipe head", "git log --oneline | head"),
    (app(TERMINAL), "rm dash rf node underscore modules", "rm -rf node_modules"),
    // Prose in a code tool: only the forms that can't be anything else.
    (app(TERMINAL), "run it again with dash dash force", "run it again with --force"),
    (app(TERMINAL), "Try it with dash dash no verify this time.", "Try it with --no-verify this time."),
    (app(TERMINAL), "pass dash v to see more", "pass -v to see more"),
    (app(TERMINAL), "Open main dot rs and fix the test.", "Open main.rs and fix the test."),
    (app(TERMINAL), "Add it to the dot env file.", "Add it to the .env file."),
    (app(TERMINAL), "It's in dot env dot local.", "It's in .env.local."),
    (app(TERMINAL), "rename it to parse underscore config", "rename it to parse_config"),
    (app(TERMINAL), "wrap backtick cargo test backtick in a code block", "wrap `cargo test` in a code block"),
    (app(TERMINAL), "push it to git hub", "push it to GitHub"),
    (app(VSCODE), "git rebase dash i", "git rebase -i"),
    (app(VSCODE), "the type script config is in tsconfig dot json", "the TypeScript config is in tsconfig.json"),
    // Chat: mentions, channels, and commands in an empty box.
    (app(SLACK), "At Priya, can you review this?", "@Priya, can you review this?"),
    (app(SLACK), "At here, the deploy is done.", "@here, the deploy is done."),
    (app(SLACK), "Thanks. At Sam can you take the next one?", "Thanks. @Sam can you take the next one?"),
    (app(SLACK), "can you ask at sign priya", "can you ask @priya"),
    (app(SLACK), "post it in pound general", "post it in #general"),
    (app(SLACK), "Pound random is the place for that.", "#random is the place for that."),
    (app(SLACK), "I put it in hash launch", "I put it in #launch"),
    (app(SLACK), "Slash remind me to call Sam at three.", "/remind me to call Sam at three"),
    (page("https://app.slack.com/client/T1/C1"), "post it in pound general", "post it in #general"),
    (titled(CHROME, "general (Channel) - Acme - Slack - Google Chrome"), "post it in pound general", "post it in #general"),
    // Social: hashtags.
    (page("https://x.com/compose/post"), "we shipped today hashtag launch", "we shipped today #launch"),
    (page("https://bsky.app/"), "Hashtag buildinpublic day three.", "#buildinpublic day three."),
    // Notes and documents.
    (app(NOTES), "tag it hashtag todo", "tag it #todo"),
    (app(NOTION), "Slash todo call the bank.", "/todo call the bank"),
    // Spreadsheets.
    (app(NUMBERS), "the total is in cell b two", "the total is in cell B2"),
    (app(NUMBERS), "add up cells b two through b ten", "add up cells B2:B10"),
    (app(NUMBERS), "Equals sum of b two through b ten.", "=SUM(B2:B10)"),
    (app(NUMBERS), "equals average B2 to B10", "=AVERAGE(B2:B10)"),
    (app(NUMBERS), "use v lookup for that", "use VLOOKUP for that"),
    // Design tools.
    (app(FIGMA), "make it hash FF5733", "make it #FF5733"),
    (app(FIGMA), "hex ff 57 33", "#FF5733"),
    (app(FIGMA), "16 pixels", "16px"),
    (app(FIGMA), "set the opacity to 50 percent.", "set the opacity to 50%."),
    // Issue trackers.
    (app(LINEAR), "fixes pound 123", "fixes #123"),
    (app(LINEAR), "this blocks ENG dash 123.", "this blocks ENG-123."),
    (app(LINEAR), "At Priya can you triage this?", "@Priya can you triage this?"),
    (page("https://github.com/rdewsnap/FnSpeak/pull/12"), "closes hash 42", "closes #42"),
    (page("https://github.com/rdewsnap/FnSpeak/pull/12"), "run it with dash dash release", "run it with --release"),
    // AI chat.
    (app(CHATGPT), "ask chat gpt to read notes dot md", "ask ChatGPT to read notes.md"),
    // Everywhere: spoken addresses.
    (app(MAIL), "email me at sam at example dot com", "email me at sam@example.com"),
    (app(MAIL), "The docs are on fnspeak dot com.", "The docs are on fnspeak.com."),
    (app(UNKNOWN), "send it to priya at acme dot co dot uk", "send it to priya@acme.co.uk"),
];

/// Ordinary speech. Each of these has to come out exactly as it went in.
const UNCHANGED: &[(At, &str)] = &[
    // The three from the brief.
    (app(MAIL), "I had to slash the budget."),
    (app(SLACK), "At the end of the day it's fine."),
    (app(NOTES), "I need to dash to the store."),
    // "slash" that isn't a command.
    (app(SLACK), "Slash the budget by ten percent."),
    (app(SLACK), "we went the slash and burn route"),
    (app(CLAUDE), "Slash the timeout in half."),
    (app(CLAUDE), "I think we should slash the scope."),
    (app(CLAUDE), "Slash is the key next to shift, and it's the one I keep hitting by accident."),
    (app(TERMINAL), "Slash and burn the old branches."),
    (app(MAIL), "Slash goal clear."),
    (app(NOTES), "Slash goal clear."),
    // A command, but not where a command can start.
    (after(SLACK, "ok so"), "slash remind me to call Sam"),
    (after(NOTION, "The plan is to"), "slash todo items from the list"),
    // "dash" and "dot" as words.
    (app(TERMINAL), "Add a dash of salt."),
    (app(TERMINAL), "He made a dash for the door."),
    (app(TERMINAL), "Dot the i's and cross the t's."),
    (app(TERMINAL), "The dot on the map is the office."),
    (app(MAIL), "run it with dash dash force"),
    (app(NOTES), "git rebase dash i"),
    (app(MAIL), "the dot com bubble"),
    (app(VSCODE), "use an underscore instead of a dash"),
    // Sentences that open with a tool's name.
    (app(TERMINAL), "Git status is clean."),
    (app(TERMINAL), "Cargo test is failing on the server crate."),
    (app(TERMINAL), "Docker is acting up again."),
    (app(TERMINAL), "Open the door for me."),
    (app(TERMINAL), "Run cargo test in the server crate and tell me what fails."),
    (app(TERMINAL), "Make sure the tests pass."),
    // "at" that isn't a mention.
    (app(SLACK), "At lunch, back in ten."),
    (app(SLACK), "I'm at Priya's place."),
    (app(SLACK), "meet me at Starbucks"),
    (app(SLACK), "look at the channel list"),
    (app(SLACK), "we're all at everyone's mercy"),
    (app(SLACK), "At Christmas we close for a week."),
    (app(MAIL), "At Priya's request, I moved it."),
    (app(MAIL), "At Sam, can you review this?"),
    (app(MAIL), "I'll be there at five."),
    (app(MAIL), "I looked at it at example.com yesterday."),
    (app(TERMINAL), "The -m flag is the one you want."),
    (app(MAIL), "He's at example level, not expert."),
    // "pound", "hash" and "hashtag" as words.
    (app(SLACK), "a pound of coffee"),
    (app(SLACK), "it weighs five pounds"),
    (app(SLACK), "pound the table if you have to"),
    (app(SLACK), "check the hash of the file"),
    (app(LINEAR), "a pound of flour"),
    (page("https://x.com/home"), "what hashtag should we use"),
    (page("https://x.com/home"), "the hashtag is trending"),
    (app(MAIL), "we shipped today hashtag launch"),
    (app(MAIL), "post it in pound general"),
    // Spreadsheet words in sentences.
    (app(NUMBERS), "the sum equals ten"),
    (app(NUMBERS), "it's a one time thing"),
    (app(NUMBERS), "my cell died on the way"),
    (app(MAIL), "the total is in cell b two"),
    // Design words in sentences.
    (app(FIGMA), "make the hash table bigger"),
    (app(FIGMA), "I'll be there at five"),
    (app(MAIL), "set the opacity to 50 percent."),
    // An app no family lists gets only the address rule.
    (app(UNKNOWN), "Slash goal clear."),
    (app(UNKNOWN), "git rebase dash i"),
    (app(UNKNOWN), "At Priya, can you review this?"),
];

fn typed(at: At, spoken: &str) -> String {
    let mut pipeline = Pipeline::new(Box::new(FixedTranscript(String::new())), VocabIndex::in_memory().unwrap(), CleanupMode::FilterOnly);
    let ctx = DictationContext {
        app_id: at.app.into(),
        window_title: at.title.into(),
        url: (!at.url.is_empty()).then(|| at.url.to_string()),
        text_before: at.before.into(),
        ..Default::default()
    };
    pipeline.clean(spoken, &ctx).unwrap().text
}

fn place(at: At) -> String {
    [at.app, at.title, at.url].iter().filter(|s| !s.is_empty()).copied().collect::<Vec<_>>().join(" | ")
}

#[test]
fn spoken_forms_become_what_the_app_expects() {
    let wrong: Vec<String> = CONVERTS
        .iter()
        .filter_map(|&(at, spoken, expected)| {
            let got = typed(at, spoken);
            (got != expected).then(|| format!("  [{}] {spoken:?}\n      expected {expected:?}\n      got      {got:?}", place(at)))
        })
        .collect();
    assert!(wrong.is_empty(), "{} of {} rows wrong:\n{}", wrong.len(), CONVERTS.len(), wrong.join("\n"));
}

#[test]
fn ordinary_speech_is_left_alone() {
    let wrong: Vec<String> = UNCHANGED
        .iter()
        .filter_map(|&(at, spoken)| {
            let got = typed(at, spoken);
            (got != spoken).then(|| format!("  [{}] {spoken:?}\n      got {got:?}", place(at)))
        })
        .collect();
    assert!(wrong.is_empty(), "{} of {} rows changed:\n{}", wrong.len(), UNCHANGED.len(), wrong.join("\n"));
}

#[test]
fn switching_app_knowledge_off_changes_nothing() {
    for &(at, spoken, _) in CONVERTS {
        let mut pipeline = Pipeline::new(Box::new(FixedTranscript(String::new())), VocabIndex::in_memory().unwrap(), CleanupMode::FilterOnly);
        pipeline.apps.enabled = false;
        let ctx = DictationContext { app_id: at.app.into(), window_title: at.title.into(), ..Default::default() };
        assert_eq!(pipeline.clean(spoken, &ctx).unwrap().text, spoken, "{}", place(at));
    }
}
