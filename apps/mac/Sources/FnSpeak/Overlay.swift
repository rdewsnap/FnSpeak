// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

import AppKit
import SwiftUI

/// A small pill that shows when FnSpeak is listening, cleaning up, done or
/// stuck. Position and size come from settings. It never takes focus.
final class Overlay {
    enum State: Equatable {
        case hidden
        case listening(handsFree: Bool)
        case working
        /// Brief confirmation that the text was inserted. When it couldn't
        /// tell there was a text box, it carries a Copy button for a while.
        case pasted
        /// The dictation had nowhere to go: the pill opens into a card with
        /// the text, Copy and Add to notes (see `CopyBar`).
        case card
        /// A neutral note, e.g. "Dictation is paused".
        case message(String)
        /// Something went wrong; one line saying what.
        case error(String)
        /// No speech model on this Mac and FnSpeak Cloud couldn't take the
        /// dictation: why, and a Download button for the models.
        case offline(String)
        /// Picked up a spelling from the user's edit; the pill offers Undo.
        case learned(String)
        /// A meeting is being recorded; clicking opens its window.
        case meeting(since: Date)
        /// Nothing happening, with "Show pill when idle" on. Clicking opens
        /// the notes bar.
        case idle
    }

    /// One of today's meetings, in the list that opens off the pill's
    /// meeting button.
    struct AgendaItem: Identifiable {
        let id: String
        let title: String
        /// "now", "in 12 min" or "2:30 PM".
        let when: String
        /// It has a call link, which can be joined alone or along with transcribing.
        let hasLink: Bool
        /// The icon of the app the call opens in, shown in place of the video symbol.
        var icon: NSImage? = nil
        /// The call link itself, so a row whose link changed is redrawn
        /// along with what clicking it opens.
        var link: URL? = nil
        /// For the meeting after today: its day, "Tomorrow" or "Tuesday",
        /// shown as a heading over it; `when` is then just the time.
        var day: String? = nil
        /// "Zoom", "Google Meet"…, for "Join on Zoom".
        var service: String? = nil
        /// Another meeting is being recorded or wrapped up, so this one can't be transcribed yet.
        var recording = false
        /// The user is in its call already, so transcribing doesn't open it.
        var inCall = false
        /// Does what the row or one of its buttons asks for.
        let run: (MeetingRowActions.Click) -> Void

        /// Today's rows join and transcribe; the one after today only joins.
        var actions: MeetingRowActions { MeetingRowActions(hasLink: hasLink, today: day == nil, recording: recording, inCall: inCall) }

        /// Shows the same thing, so the list needn't be redrawn (which
        /// would lose the hover under the pointer).
        static func sameRow(_ a: AgendaItem, _ b: AgendaItem) -> Bool {
            a.id == b.id && a.title == b.title && a.when == b.when && a.day == b.day
                && a.hasLink == b.hasLink && a.link == b.link && a.icon === b.icon
                && a.service == b.service && a.recording == b.recording && a.inCall == b.inCall
        }
    }

    /// A meeting the idle pill is offering to record.
    struct MeetingPrompt: Equatable {
        let id: String
        let title: String
        /// "now" or "in 5 min"; empty for a call that was noticed.
        let when: String
        /// The button: "Record" or "Join and Record".
        let action: String
        /// A call app is in use, as opposed to a meeting coming up.
        let detected: Bool
        /// The service's logo or its app's icon, beside the name; nil draws
        /// the plain camera for a call, or a calendar for a meeting without one.
        var icon: NSImage? = nil
        /// "Zoom", "Google Meet"…, when the meeting has a call link.
        var service: String? = nil

        /// The small line over the name: "Transcribe meeting", "On now" or "Starts in 5 min".
        static func heading(detected: Bool, when: String) -> String {
            if detected { return "Transcribe meeting" }
            return when == "now" ? "On now" : "Starts \(when)"
        }
    }

    /// The words a dictation has heard so far, cut to the end of what was
    /// said so the pill stays a line or two however long it runs.
    /// How the listening pill widens for new words: slow, with no bounce.
    static let pillGrowth = Animation.spring(response: 0.62, dampingFraction: 1)
    /// How new words appear: a soft fade that starts a beat after the pill
    /// begins to make room, so the pill is always ahead of its text.
    static let wordsFade = Animation.easeInOut(duration: 0.5).delay(0.12)

    struct LiveWords: Equatable {
        /// About two lines of the pill at its widest.
        static let limit = 120
        static let none = LiveWords(settled: "", pending: "")
        /// Won't change.
        let settled: String
        /// Still being worked on: drawn dimmed.
        let pending: String

        var isEmpty: Bool { settled.isEmpty && pending.isEmpty }

        init(settled: String, pending: String) {
            let settled = settled.trimmingCharacters(in: .whitespaces), pending = pending.trimmingCharacters(in: .whitespaces)
            let gap = settled.isEmpty || pending.isEmpty ? 0 : 1
            guard settled.count + gap + pending.count > Self.limit else {
                (self.settled, self.pending) = (settled, pending)
                return
            }
            // One character goes on the ellipsis.
            let budget = Self.limit - 1
            if pending.count + 1 >= budget {
                (self.settled, self.pending) = ("", "…" + Self.end(of: pending, keeping: budget))
            } else {
                let room = budget - pending.count - 1
                let kept = Self.end(of: settled, keeping: room)
                (self.settled, self.pending) = (kept.isEmpty ? "" : "…" + kept, pending)
            }
        }

        private init(shownSettled: String, shownPending: String) {
            (settled, pending) = (shownSettled, shownPending)
        }

        /// How many lines `text` takes at `width` in the pill's font.
        static func lines(of text: String, width: CGFloat, fontSize: CGFloat) -> Int {
            let font = NSFont.systemFont(ofSize: fontSize, weight: .medium)
            let box = (text as NSString).boundingRect(
                with: CGSize(width: width, height: .greatestFiniteMagnitude),
                options: [.usesLineFragmentOrigin, .usesFontLeading], attributes: [.font: font])
            return Int((box.height / NSLayoutManager().defaultLineHeight(for: font)).rounded())
        }

        /// These words cut from the front, a word at a time, until they sit
        /// on two lines of `width`. SwiftUI's own head truncation cuts each
        /// line separately and mid-word, which drops words from the middle.
        func fitting(width: CGFloat, fontSize: CGFloat) -> LiveWords {
            let gap = settled.isEmpty || pending.isEmpty ? "" : " "
            let whole = settled + gap + pending
            guard Self.lines(of: whole, width: width, fontSize: fontSize) > 2 else { return self }
            var words = whole.drop { $0 == "…" }.split(separator: " ", omittingEmptySubsequences: true)
            var shown = whole
            while words.count > 1 {
                words.removeFirst()
                shown = "…" + words.joined(separator: " ")
                if Self.lines(of: shown, width: width, fontSize: fontSize) <= 2 { break }
            }
            // The dimmed words are the end of it, as many as are still there.
            let dimmed = min(pending.count, shown.count - 1)
            let solid = shown.dropLast(dimmed).trimmingCharacters(in: .whitespaces)
            return LiveWords(shownSettled: solid == "…" ? "" : solid, shownPending: (solid == "…" ? "…" : "") + shown.suffix(dimmed))
        }

        /// The last words of `text` that fit in `count` characters.
        private static func end(of text: String, keeping count: Int) -> String {
            guard count > 0 else { return "" }
            guard text.count > count else { return text }
            var tail = Substring(text.suffix(count))
            // Cut inside a word: start at the next one.
            if text.dropLast(count).last?.isWhitespace == false {
                tail = tail.drop { !$0.isWhitespace }
            }
            return String(tail.drop { $0.isWhitespace })
        }
    }

    /// What the listening pill shows and how wide its text is. With words
    /// on the way it's one layout from the first moment: "…" at once, then
    /// the words, its width following them on one line up to the full
    /// width, then two lines cut from the front. Without them, "Listening".
    struct ListeningLayout: Equatable {
        enum Content: Equatable {
            case label(String)
            case words(LiveWords)
        }
        let content: Content
        /// The width of the words, or of the label as it's drawn.
        let textWidth: CGFloat
        let lines: Int
        /// Hands-free with words: "fn to finish", small and dimmed after them.
        let hint: String?
        let hintWidth: CGFloat

        /// Before anything's been heard.
        static let waiting = LiveWords(settled: "", pending: "…")
        /// The widest the words get, which is the width they always had.
        static func fullWidth(scale: CGFloat) -> CGFloat { min(330 * scale, 360) }
        static func fontSize(scale: CGFloat) -> CGFloat { 12 * scale }
        static func hintFontSize(scale: CGFloat) -> CGFloat { 10.5 * scale }
        /// Between the words and the hint, as between the bars and the words.
        static func spacing(scale: CGFloat) -> CGFloat { 8 * scale }

        /// One line of `text` in the pill's font, rounded up so the drawn
        /// text never needs to wrap.
        static func width(of text: String, fontSize: CGFloat, weight: NSFont.Weight = .medium) -> CGFloat {
            let font = NSFont.systemFont(ofSize: fontSize, weight: weight)
            return ((text as NSString).size(withAttributes: [.font: font]).width + 1).rounded(.up)
        }

        static func make(expectingWords: Bool, live: LiveWords, handsFree: Bool, hotkey: String, scale: CGFloat) -> ListeningLayout {
            let size = fontSize(scale: scale)
            guard expectingWords || !live.isEmpty else {
                let label = handsFree ? "Listening — press \(hotkey) to finish" : "Listening"
                return ListeningLayout(content: .label(label), textWidth: width(of: label, fontSize: size), lines: 1, hint: nil, hintWidth: 0)
            }
            let hint = handsFree ? "\(hotkey) to finish" : nil
            let hintWidth = hint.map { width(of: $0, fontSize: hintFontSize(scale: scale)) } ?? 0
            // The hint takes its room out of the words, so the pill is never
            // wider than it was without one.
            let cap = fullWidth(scale: scale) - (hint == nil ? 0 : hintWidth + spacing(scale: scale))
            let words = live.isEmpty ? waiting : live
            let gap = words.settled.isEmpty || words.pending.isEmpty ? "" : " "
            let oneLine = width(of: words.settled + gap + words.pending, fontSize: size)
            if oneLine <= cap {
                return ListeningLayout(content: .words(words), textWidth: oneLine, lines: 1, hint: hint, hintWidth: hintWidth)
            }
            return ListeningLayout(content: .words(words.fitting(width: cap, fontSize: size)), textWidth: cap, lines: 2,
                                   hint: hint, hintWidth: hintWidth)
        }
    }

    /// A question the idle pill asks before doing something a stray click
    /// shouldn't do on its own, like recording when no call is on.
    struct Confirmation: Equatable {
        /// The small line on top: "No call detected".
        let heading: String
        /// "Transcribe anyway?"
        let question: String
        /// The button that goes ahead: "Transcribe".
        let action: String
        var symbol = "record.circle"
        var cancel = "Cancel"
        /// One line: `heading` and a small `action` button, nothing else.
        /// Esc or a click anywhere else puts it away. For notes that matter
        /// less than a question, like a dictation that didn't come through.
        var brief = false
        /// Tells two questions apart, even with the same words, so a click
        /// meant for one never answers the next.
        var id = UUID()

        /// The one-line card offering to try a dictation again.
        static func tryAgain(_ heading: String) -> Confirmation {
            Confirmation(heading: heading, question: "", action: "Try again", symbol: "arrow.clockwise", cancel: "", brief: true)
        }

        /// How long the one-line card stays when nobody touches it.
        static let briefLifetime: TimeInterval = 4
    }

    /// "Meeting over?", asked on the pill while a meeting records and has
    /// gone quiet (see `MeetingEndMonitor`). Answered with End or Keep going.
    struct MeetingEndAsk: Equatable {
        /// The small line on top.
        let heading: String
    }

    final class Model: ObservableObject {
        @Published var state: State = .hidden
        @Published var prompt: MeetingPrompt?
        /// Asked over the recording pill while the state is `.meeting`.
        @Published var endAsk: MeetingEndAsk?
        var endAskEnd: (() -> Void)?
        var endAskKeepGoing: (() -> Void)?
        var promptAction: (() -> Void)?
        var dismissPrompt: (() -> Void)?
        /// Asked over the prompt while it's up; drawn in its place.
        @Published var confirmation: Confirmation?
        var confirmAction: (() -> Void)?
        var cancelConfirmation: (() -> Void)?

        /// A click on the question `id`: goes ahead, or doesn't. Nothing
        /// when another question has taken its place.
        func answer(_ id: UUID, go: Bool) {
            guard confirmation?.id == id else { return }
            (go ? confirmAction : cancelConfirmation)?()
        }
        @Published var level: Float = 0
        /// What the dictation has heard so far, while listening.
        @Published var live = LiveWords.none
        /// This dictation will send words as it hears them, so the pill
        /// starts with "…" instead of "Listening".
        @Published var expectingWords = false
        @Published var scale: CGFloat = 1
        @Published var alignment: Alignment = .bottom
        /// Degrees the pill is turned from upright, while it swings round to
        /// a new edge mid-drag. Zero at rest.
        @Published var turn: Double = 0
        var undo: (() -> Void)?
        /// The offline pill's Download button.
        var getModels: (() -> Void)?
        var openMeeting: (() -> Void)?
        /// What the idle pill's menu offers.
        var actions: [PillAction] = []
        /// What's left of today's calendar.
        @Published var agenda: [AgendaItem] = []
        /// The next meeting after today, under a line below today's.
        @Published var later: AgendaItem?
        @Published var calendarConnected = true
        var connectCalendar: (() -> Void)?
        /// For DevTools: the agenda row under the pointer, and which of its buttons.
        var previewHover: (row: String, button: String?)?
        /// The pointer is on the pill (or the band around it).
        @Published var pointerInside = false
        /// Where the pill is in its window, top-left origin. Everything
        /// outside it lets clicks through to whatever is underneath.
        var hitFrame = CGRect.zero
        var hitFrameChanged: (() -> Void)?
        /// What the card shows, while the state is `.card`.
        var card: CopyBar.Model?
        /// "Pasted" has a Copy button, and whether it has been used.
        @Published var pastedCopy = false
        @Published var pastedCopied = false
        var copyPasted: (() -> Void)?
    }

    /// One thing the idle pill's menu can do.
    struct PillAction: Identifiable {
        let id: String
        let symbol: String
        let label: String
        /// The tooltip: the shortcut for the same thing, where there is one.
        let hint: String
        /// Its shortcut, shown in bold on the hover label.
        var key: String?
        /// Buttons that take the menu's place when this one is clicked,
        /// instead of `run`.
        var choices: [PillAction] = []
        let run: () -> Void
    }

    /// Which buttons the open pill shows, and what a click on one does.
    struct PillMenu: Equatable {
        enum Click { case run, stay }

        /// How long the pill stays open once the pointer leaves it, and
        /// longer with choices up, which were asked for with a click.
        static let grace: TimeInterval = 0.3
        static let choosingGrace: TimeInterval = 2.5

        /// The action whose choices are up, and since when.
        private var choosing: String?
        private var since = Date.distantPast

        init(choosing: String? = nil) { self.choosing = choosing }

        var isChoosing: Bool { choosing != nil }

        func shown(_ actions: [PillAction]) -> [PillAction] {
            actions.first { $0.id == choosing }?.choices ?? actions
        }

        mutating func click(_ action: PillAction, at now: Date = Date()) -> Click {
            if !action.choices.isEmpty {
                choosing = action.id
                since = now
                return .stay
            }
            // The second half of a double click, on a choice that has only
            // just come up under the pointer.
            if isChoosing, now.timeIntervalSince(since) < NSEvent.doubleClickInterval { return .stay }
            close()
            return .run
        }

        mutating func close() { choosing = nil }
    }

    /// Whether a press has travelled far enough to be moving the pill. A
    /// quick click often slips a few points and is still a click.
    static func isDrag(from start: NSPoint, to now: NSPoint) -> Bool {
        hypot(now.x - start.x, now.y - start.y) >= 8
    }

    /// The idle pill's menu, in order.
    var actions: [PillAction] {
        get { model.actions }
        set {
            // Meetings switched on or off add or take away a button.
            model.objectWillChange.send()
            model.actions = newValue
        }
    }

    /// Room for a row of text at the top or bottom of the screen, and for
    /// the fullest agenda (six of today's and the next day's) at the largest
    /// pill size.
    static let panelSize = NSSize(width: 460, height: 400)
    /// On the left or right the idle pill's menu is a column, and the agenda
    /// sits beside it.
    static let sidePanelSize = NSSize(width: 460, height: 350)
    /// The canvas for DevTools renders of the working pill, which needs no
    /// room for the agenda; the site artwork is laid out for this size.
    private static let renderSize = NSSize(width: 460, height: 300)

    /// The window for the pill on one edge.
    static func panelSize(for alignment: Alignment) -> NSSize {
        alignment == .leading || alignment == .trailing ? sidePanelSize : panelSize
    }
    /// How far the pill sits from the side of the screen it rests on.
    fileprivate static let edgeInset: CGFloat = 4

    private let prefs = Preferences.shared
    private let model = Model()
    private var hideToken = 0
    /// While set, the pill rests on the meeting state instead of hiding.
    private var meetingSince: Date?
    private lazy var panel: NSPanel = {
        let panel = NSPanel(
            contentRect: NSRect(origin: .zero, size: Self.panelSize),
            styleMask: [.borderless, .nonactivatingPanel],
            backing: .buffered,
            defer: true
        )
        panel.isFloatingPanel = true
        panel.level = .statusBar
        panel.backgroundColor = .clear
        panel.isOpaque = false
        panel.hasShadow = false
        panel.ignoresMouseEvents = true
        panel.collectionBehavior = [.canJoinAllSpaces, .fullScreenAuxiliary]
        let host = ClickThroughHostingView(rootView: PillView(model: model))
        host.dragFrame = { [weak self] in self?.restingPillFrame ?? .zero }
        host.shownCard = { [weak self] in self?.model.confirmation?.id }
        host.dragMoved = { [weak self] in self?.dragMoved() }
        host.dragEnded = { [weak self] in self?.dragEnded() }
        panel.contentView = host
        model.hitFrameChanged = { [weak self] in self?.updateClickThrough() }
        // Pointer movement over other apps arrives through the first of
        // these, over the pill itself through the second.
        NSEvent.addGlobalMonitorForEvents(matching: [.mouseMoved, .leftMouseDragged]) { [weak self] _ in
            self?.updateClickThrough()
        }
        NSEvent.addLocalMonitorForEvents(matching: [.mouseMoved, .leftMouseDragged]) { [weak self] event in
            self?.updateClickThrough()
            return event
        }
        panel.acceptsMouseMovedEvents = true
        return panel
    }()

    /// The state on show has something to click.
    private var interactive = false
    private var draggingPill = false
    private var pointerTimer: Timer?

    /// The window is much bigger than the pill, so it only takes clicks
    /// while the pointer is on the pill. Everywhere else they pass through
    /// to whatever is underneath.
    private func updateClickThrough() {
        var inside = false
        if draggingPill {
            inside = true
        } else if interactive, panel.isVisible, model.hitFrame.width > 0 {
            let frame = panel.frame, hit = model.hitFrame
            let rect = NSRect(x: frame.minX + hit.minX, y: frame.maxY - hit.maxY, width: hit.width, height: hit.height)
            inside = rect.contains(NSEvent.mouseLocation)
        }
        if panel.ignoresMouseEvents == inside { panel.ignoresMouseEvents = !inside }
        if model.pointerInside != inside { model.pointerInside = inside }
        // Once it's taking events the monitors can miss the pointer leaving,
        // so keep looking until it has.
        if inside, pointerTimer == nil {
            pointerTimer = Timer.scheduledTimer(withTimeInterval: 0.1, repeats: true) { [weak self] _ in self?.updateClickThrough() }
        } else if !inside {
            pointerTimer?.invalidate()
            pointerTimer = nil
        }
    }

    /// Where the pointer took hold of the window, so it doesn't jump.
    private var grabOffset: NSPoint?

    /// The pill's frame while it's the idle or meeting pill, which can be
    /// picked up and moved. Messages and dictation can't.
    private var restingPillFrame: CGRect {
        switch model.state {
        case .idle, .meeting: return model.hitFrame
        default: return .zero
        }
    }

    /// The edge the pill is heading for in this drag.
    private var dragSide: String?

    /// How near the pointer is to each side, as a share of the screen, so a
    /// wide display doesn't make the top and bottom win every time.
    private func sideShares(at mouse: NSPoint) -> [String: CGFloat]? {
        let screen = NSScreen.screens.first { $0.frame.contains(mouse) } ?? NSScreen.main
        guard let frame = screen?.visibleFrame, frame.width > 0, frame.height > 0 else { return nil }
        return ["bottom": (mouse.y - frame.minY) / frame.height, "top": (frame.maxY - mouse.y) / frame.height,
                "left": (mouse.x - frame.minX) / frame.width, "right": (frame.maxX - mouse.x) / frame.width]
    }

    /// Mid-drag: the pill comes along with the pointer, and swings round to
    /// lie along whichever edge it's now nearest, before it's let go.
    private func dragMoved() {
        let mouse = NSEvent.mouseLocation
        if grabOffset == nil {
            draggingPill = true
            grabOffset = NSPoint(x: mouse.x - panel.frame.minX, y: mouse.y - panel.frame.minY)
            dragSide = prefs.overlayPosition == "cursor" || prefs.overlayPosition == "hidden" ? "bottom" : prefs.overlayPosition
        }
        if let shares = sideShares(at: mouse), let nearest = shares.min(by: { $0.value < $1.value }),
           let current = dragSide, nearest.key != current,
           // Clearly nearer, so it doesn't flap along a diagonal.
           nearest.value < (shares[current] ?? 1) - 0.04 {
            turnPill(to: nearest.key, from: current, at: mouse)
        }
        guard let grabOffset else { return }
        panel.setFrameOrigin(NSPoint(x: mouse.x - grabOffset.x, y: mouse.y - grabOffset.y))
    }

    /// Lay the pill along another edge while it's still in the hand. Its
    /// window is a different shape for a side than for top or bottom, so the
    /// window is swapped under the pointer and the pill turns into place.
    private func turnPill(to side: String, from old: String, at mouse: NSPoint) {
        dragSide = side
        let upright = side == "left" || side == "right"
        let size = upright ? Self.sidePanelSize : Self.panelSize
        // Where the pill sits in its window: against the edge it belongs to.
        let reach: CGFloat = 18
        let origin: NSPoint
        switch side {
        case "top": origin = NSPoint(x: mouse.x - size.width / 2, y: mouse.y - size.height + reach)
        case "left": origin = NSPoint(x: mouse.x - reach, y: mouse.y - size.height / 2)
        case "right": origin = NSPoint(x: mouse.x - size.width + reach, y: mouse.y - size.height / 2)
        default: origin = NSPoint(x: mouse.x - size.width / 2, y: mouse.y - reach)
        }
        let wasUpright = old == "left" || old == "right"
        // Start turned back to how it lay, then swing to rest.
        model.turn = wasUpright == upright ? 180 : (upright ? -90 : 90)
        switch side {
        case "top": model.alignment = .top
        case "left": model.alignment = .leading
        case "right": model.alignment = .trailing
        default: model.alignment = .bottom
        }
        panel.setFrame(NSRect(origin: origin, size: size), display: true)
        grabOffset = NSPoint(x: mouse.x - origin.x, y: mouse.y - origin.y)
        DispatchQueue.main.async {
            withAnimation(.spring(response: 0.32, dampingFraction: 0.78)) { self.model.turn = 0 }
        }
    }

    /// Let go: it never stays out in the open. It settles on the side it
    /// was heading for, and that becomes its position.
    private func dragEnded() {
        defer {
            draggingPill = false
            grabOffset = nil
            dragSide = nil
            model.turn = 0
            updateClickThrough()
        }
        var side = prefs.overlayPosition == "cursor" || prefs.overlayPosition == "hidden" ? "bottom" : prefs.overlayPosition
        // A press that never moved leaves it where it was.
        if grabOffset != nil, let dragSide {
            side = dragSide
            if prefs.overlayPosition != side { prefs.overlayPosition = side }
        }
        place(side)
    }

    #if FNSPEAK_CAPTURE && !FNSPEAK_TESTER
    /// For `TestDriver`: what the pill is showing.
    var testSummary: String {
        "state \(model.state), question \(model.confirmation.map { "\($0.heading) [\($0.action)]" } ?? "none"), window \(panel.isVisible ? "shown" : "hidden")"
    }
    #endif

    /// Nothing in progress, so a toast won't cover anything.
    var isIdle: Bool {
        switch model.state {
        case .hidden, .pasted, .message, .error, .offline, .learned, .meeting, .idle: return true
        // The card is waiting to be used; a toast mustn't take its place.
        case .listening, .working, .card: return false
        }
    }

    /// Open the pill into the card, where the pill is.
    func showCard(_ card: CopyBar.Model) {
        model.card = card
        show(.card)
    }

    /// Fold the card back, if it's still this one on show.
    func hideCard(_ card: CopyBar.Model) {
        guard isShowing(card: card) else { return }
        show(.hidden)
    }

    func isShowing(card: CopyBar.Model) -> Bool {
        model.state == .card && model.card === card && panel.isVisible
    }

    /// Say a dictation can't happen without the models, with a button that
    /// gets them.
    func showOffline(_ text: String, getModels: @escaping () -> Void) {
        show(.offline(text))
        model.getModels = { [weak self] in
            self?.show(.hidden)
            getModels()
        }
    }

    /// "Pasted", with a Copy button for `text` when the paste went in blind.
    func showPasted(copying text: String?) {
        pastedCopyText = text
        show(.pasted)
    }

    /// Set just before showing "Pasted"; read and cleared by `show`.
    private var pastedCopyText: String?
    /// How long "Pasted" stays up with its Copy button.
    static let pastedCopyLifetime: TimeInterval = 4

    func showLearned(_ text: String, undo: @escaping () -> Void) {
        model.undo = { [weak self] in
            undo()
            self?.show(.hidden)
        }
        show(.learned(text))
    }

    /// For DevTools: the idle pill open on one edge, with one button hovered.
    static func previewView(alignment: Alignment, hovering: String?, agenda: [AgendaItem]? = nil, later: AgendaItem? = nil,
                            scale: CGFloat = 1, agendaHover: (row: String, button: String?)? = nil,
                            extra: [PillAction] = [], choosing: String? = nil) -> NSView {
        let model = Model()
        model.previewHover = agendaHover
        model.alignment = alignment
        model.scale = scale
        model.state = .idle
        model.actions = [
            PillAction(id: "dictate", symbol: "mic.fill", label: "Dictate", hint: "Start dictating.", key: "fn") {},
            PillAction(id: "note", symbol: "square.and.pencil", label: "Note", hint: "Jot a note and start talking.") {},
            PillAction(id: "meeting", symbol: "record.circle", label: "Meeting", hint: "Record and transcribe a meeting.") {},
        ] + extra
        model.agenda = agenda ?? []
        model.later = later
        let side = alignment == .leading || alignment == .trailing
        let host = NSHostingView(rootView: PillView(model: model, open: true, hovering: hovering, agenda: agenda != nil, choosing: choosing).background(Color.gray))
        host.frame = NSRect(origin: .zero, size: side ? sidePanelSize : panelSize)
        return host
    }

    /// For DevTools: the pill in one of its working states, on nothing, so it
    /// can be laid over other artwork.
    static func previewView(state: State, level: Float = 0, live: LiveWords = .none, expectingWords: Bool = false,
                            alignment: Alignment = .bottom, pastedCopy: Bool = false, copied: Bool = false,
                            scale: CGFloat = 1) -> NSView {
        let model = Model()
        model.alignment = alignment
        model.state = state
        model.level = level
        model.live = live
        model.expectingWords = expectingWords
        model.scale = scale
        model.pastedCopy = pastedCopy
        model.pastedCopied = copied
        let host = NSHostingView(rootView: PillView(model: model, open: false, hovering: nil, agenda: false))
        host.frame = NSRect(origin: .zero, size: NSSize(width: renderSize.width * scale, height: renderSize.height * scale))
        return host
    }

    /// For DevTools and tests: the card in the pill's window on one edge, the
    /// window's full size, over a stand-in for a screen when `backdrop`.
    static func previewView(card text: String, alignment: Alignment, scale: CGFloat, copied: Bool = false,
                            note: CopyBar.NoteState = .idle, backdrop: Bool = false) -> NSView {
        let model = Model()
        model.alignment = alignment
        model.scale = scale
        model.card = CopyBar.previewModel(text: text, copied: copied, note: note)
        model.state = .card
        let view = PillView(model: model, open: false, hovering: nil, agenda: false)
            .background(backdrop ? Color(white: 0.86) : Color.clear)
        let host = NSHostingView(rootView: view)
        host.frame = NSRect(origin: .zero, size: panelSize(for: alignment))
        return host
    }

    /// For DevTools: the idle pill asking before it does something.
    static func previewView(confirmation: Confirmation, alignment: Alignment = .bottom, scale: CGFloat = 1) -> NSView {
        let model = Model()
        model.alignment = alignment
        model.state = .idle
        model.scale = scale
        model.confirmation = confirmation
        let host = NSHostingView(rootView: PillView(model: model, open: false, hovering: nil, agenda: false))
        host.frame = NSRect(origin: .zero, size: NSSize(width: renderSize.width * scale, height: 120 * scale))
        return host
    }

    /// For DevTools: the idle pill offering a meeting.
    static func previewView(prompt: MeetingPrompt, alignment: Alignment = .bottom, scale: CGFloat = 1) -> NSView {
        let model = Model()
        model.alignment = alignment
        model.state = .idle
        model.scale = scale
        model.prompt = prompt
        let host = NSHostingView(rootView: PillView(model: model, open: false, hovering: nil, agenda: false))
        host.frame = NSRect(origin: .zero, size: NSSize(width: renderSize.width * scale, height: 120 * scale))
        return host
    }

    /// For DevTools and tests: the recording pill asking "Meeting over?".
    static func previewView(endAsk: MeetingEndAsk, alignment: Alignment = .bottom, scale: CGFloat = 1) -> NSView {
        let model = Model()
        model.alignment = alignment
        model.state = .meeting(since: Date().addingTimeInterval(-3_725))
        model.scale = scale
        model.endAsk = endAsk
        let host = NSHostingView(rootView: PillView(model: model, open: false, hovering: nil, agenda: false))
        host.frame = NSRect(origin: .zero, size: NSSize(width: renderSize.width * scale, height: 120 * scale))
        return host
    }

    /// Ask "Meeting over?" on the recording pill, which comes out to ask even
    /// when the pill is kept hidden: a question nobody can see would end the
    /// meeting in a minute without anyone having been asked. It takes the
    /// place of a passing state (a message, a pasted flash) and the pill goes
    /// back to being the recording pill under it. Returns whether the
    /// question is on screen; when it isn't, nothing may end on its timeout.
    @discardableResult
    func showMeetingEndAsk(_ ask: MeetingEndAsk, keepGoing: @escaping () -> Void, end: @escaping () -> Void) -> Bool {
        var recording = false
        if case .meeting = model.state { recording = true }
        guard recording || meetingSince != nil else { return false }
        model.endAskKeepGoing = keepGoing
        model.endAskEnd = end
        model.endAsk = ask
        if !recording, let since = meetingSince {
            show(.meeting(since: since))
        } else if !panel.isVisible {
            model.scale = Self.scale(prefs.overlaySize)
            let position = prefs.overlayPosition
            place(position == "cursor" || position == "hidden" ? "bottom" : position)
            panel.orderFrontRegardless()
        }
        interactive = true
        updateClickThrough()
        return meetingEndAskVisible
    }

    /// The question is on the pill and the pill is on screen.
    var meetingEndAskVisible: Bool {
        guard model.endAsk != nil, panel.isVisible else { return false }
        if case .meeting = model.state { return true }
        return false
    }

    /// Take the question away, answered or not.
    func clearMeetingEndAsk() {
        model.endAskKeepGoing = nil
        model.endAskEnd = nil
        guard model.endAsk != nil else { return }
        model.endAsk = nil
        // It came out of hiding to ask; it goes back.
        if case .meeting = model.state, prefs.overlayPosition == "hidden" { panel.orderOut(nil) }
    }

    func showMeeting(since: Date, onTap: @escaping () -> Void) {
        endConfirmation()
        meetingSince = since
        model.openMeeting = onTap
        show(.meeting(since: since))
    }

    func endMeeting() {
        clearMeetingEndAsk()
        meetingSince = nil
        model.openMeeting = nil
        if case .meeting = model.state { show(.hidden) }
    }

    /// Offer a meeting on the idle pill, or stop offering one.
    func setAgenda(_ items: [AgendaItem], later: AgendaItem? = nil, calendarConnected: Bool, connect: @escaping () -> Void) {
        model.connectCalendar = connect
        if model.calendarConnected != calendarConnected { model.calendarConnected = calendarConnected }
        if !(model.agenda.count == items.count && zip(model.agenda, items).allSatisfy(AgendaItem.sameRow)) { model.agenda = items }
        switch (model.later, later) {
        case (nil, nil): break
        case let (old?, new?) where AgendaItem.sameRow(old, new): break
        default: model.later = later
        }
    }

    func setMeetingPrompt(_ prompt: MeetingPrompt?, action: (() -> Void)? = nil, dismiss: (() -> Void)? = nil) {
        model.promptAction = action
        model.dismissPrompt = dismiss
        guard model.prompt != prompt else { return }
        model.prompt = prompt
        refreshIdle()
    }

    /// Bumped whenever a question is asked or answered, so a timeout only
    /// clears the question it was set for.
    private var confirmToken = 0

    /// Ask on the idle pill before going ahead. Cancel, or leaving it for
    /// `timeout` seconds, does nothing; it waits while the pointer is on it.
    func confirm(_ confirmation: Confirmation, timeout: TimeInterval = 8, action: @escaping () -> Void) {
        confirmToken += 1
        // The question this replaces stops watching for Esc and clicks.
        stopWatchingForDismissal()
        let token = confirmToken
        model.confirmAction = { [weak self] in
            self?.endConfirmation()
            action()
        }
        model.cancelConfirmation = { [weak self] in self?.endConfirmation() }
        model.confirmation = confirmation
        refreshIdle()
        expire(token, after: timeout)
        if confirmation.brief { watchForDismissal() }
    }

    /// Watching for Esc and clicks away while a brief card is up.
    private var dismissMonitors: [Any] = []
    var isWatchingForDismissal: Bool { !dismissMonitors.isEmpty }

    /// Esc, or a click anywhere but the card, puts a brief card away. The
    /// card never takes focus, so Esc is seen through a global monitor,
    /// which only hears keys while FnSpeak has Accessibility; without it
    /// the card still goes on its own.
    private func watchForDismissal() {
        stopWatchingForDismissal()
        let clicks: NSEvent.EventTypeMask = [.leftMouseDown, .rightMouseDown, .otherMouseDown]
        let escape: UInt16 = 53
        if let global = NSEvent.addGlobalMonitorForEvents(matching: clicks.union(.keyDown), handler: { [weak self] event in
            guard event.type != .keyDown || event.keyCode == escape else { return }
            self?.endConfirmation()
        }) { dismissMonitors.append(global) }
        // Clicks in FnSpeak's own windows, and Esc while one of them has focus.
        if let local = NSEvent.addLocalMonitorForEvents(matching: clicks.union(.keyDown), handler: { [weak self] event in
            guard let self else { return event }
            if event.type == .keyDown {
                guard event.keyCode == escape else { return event }
                self.endConfirmation()
                return event
            }
            if event.window !== self.panel { self.endConfirmation() }
            return event
        }) { dismissMonitors.append(local) }
    }

    private func stopWatchingForDismissal() {
        dismissMonitors.forEach(NSEvent.removeMonitor)
        dismissMonitors = []
    }

    private func expire(_ token: Int, after delay: TimeInterval) {
        DispatchQueue.main.asyncAfter(deadline: .now() + delay) { [weak self] in
            guard let self, self.confirmToken == token else { return }
            // Reaching for a button: give it a little longer.
            if self.model.pointerInside { return self.expire(token, after: 2) }
            self.endConfirmation()
        }
    }

    /// Stop asking, if anything was being asked.
    func endConfirmation() {
        confirmToken += 1
        stopWatchingForDismissal()
        model.confirmAction = nil
        model.cancelConfirmation = nil
        guard model.confirmation != nil else { return }
        model.confirmation = nil
        refreshIdle()
    }

    /// Show or drop the idle pill after its setting changed.
    func refreshIdle() {
        switch model.state {
        case .hidden, .idle: show(.hidden)
        default: break
        }
    }

    func show(_ state: State) {
        var state = state
        if state == .hidden {
            if let since = meetingSince {
                state = .meeting(since: since)
            } else if (prefs.showPillWhenIdle || model.prompt != nil || model.confirmation != nil) && prefs.overlayPosition != "hidden" {
                // A meeting to offer, or a question, brings the pill out even when it's kept away.
                state = .idle
            }
        }
        let wasIdle = model.state == .idle
        hideToken += 1
        let token = hideToken
        // A new dictation starts with nothing heard; leaving listening clears it.
        if case .listening = state, case .listening = model.state {} else if !model.live.isEmpty { model.live = .none }
        // Only "Pasted" from `showPasted` carries a Copy button.
        let copyText = state == .pasted ? pastedCopyText : nil
        pastedCopyText = nil
        model.pastedCopy = copyText != nil
        model.pastedCopied = false
        model.copyPasted = copyText.map { text in { [weak self] in
            let pb = NSPasteboard.general
            pb.clearContents()
            pb.setString(text, forType: .string)
            guard let self else { return }
            self.model.pastedCopied = true
            // Long enough to see it worked.
            self.expireState(self.hideToken, after: 0.9)
        } }
        if state == .card {
            // The card grows out of the pill. It goes at once: whatever
            // follows (often a new dictation) shouldn't sit under it.
            withAnimation(.spring(response: 0.3, dampingFraction: 0.86)) { model.state = state }
        } else {
            model.state = state
        }
        if case .offline = state {} else { model.getModels = nil }
        switch state {
        case .learned, .card, .offline:
            interactive = true
        case .pasted:
            model.undo = nil
            interactive = copyText != nil
        case .meeting, .idle:
            model.undo = nil
            interactive = true
        default:
            model.undo = nil
            interactive = false
        }
        defer { updateClickThrough() }
        if state == .hidden {
            panel.orderOut(nil)
            return
        }

        // With the pill hidden, only problems and notes still appear.
        let position = prefs.overlayPosition
        switch state {
        case .message, .error, .offline, .learned, .card: break
        case .meeting where model.endAsk != nil: break
        default: if position == "hidden" { return panel.orderOut(nil) }
        }

        model.scale = Self.scale(prefs.overlaySize)
        // The idle pill can't follow the pointer around, so it waits at the
        // bottom; a dictation starting from it moves to the pointer.
        var resting = state == .idle
        if case .meeting = state { resting = true }
        if resting {
            place(position == "cursor" ? "bottom" : position)
        } else if !panel.isVisible || position != "cursor" || wasIdle {
            place(position)
        }
        panel.orderFrontRegardless()

        let lifetime: TimeInterval?
        switch state {
        case .pasted: lifetime = copyText == nil ? 0.6 : Self.pastedCopyLifetime
        case .message: lifetime = 2.5
        case .error, .learned: lifetime = 4
        case .offline: lifetime = 7
        default: lifetime = nil
        }
        if let lifetime { expireState(token, after: lifetime) }
    }

    /// Hide the state shown under `token` after `delay`, unless a newer
    /// state has replaced it. A Copy button on it waits for a pointer that's
    /// reaching for it.
    private func expireState(_ token: Int, after delay: TimeInterval) {
        DispatchQueue.main.asyncAfter(deadline: .now() + delay) { [weak self] in
            guard let self, self.hideToken == token else { return }
            if self.model.pastedCopy, !self.model.pastedCopied, self.model.pointerInside {
                return self.expireState(token, after: 1)
            }
            self.show(.hidden)
        }
    }

    func setLevel(_ level: Float) {
        model.level = level
    }

    /// Set before showing `.listening`: whether this dictation will send
    /// words while it's heard. Off when the setting is, and on FnSpeak
    /// Cloud, which sends nothing until release.
    var expectingWords: Bool {
        get { model.expectingWords }
        set { if model.expectingWords != newValue { model.expectingWords = newValue } }
    }

    /// The words heard so far. Ignored unless the pill is listening.
    func setLive(_ words: LiveWords) {
        guard case .listening = model.state, model.live != words else { return }
        model.live = words
    }

    private func place(_ position: String) {
        let size = position == "left" || position == "right" ? Self.sidePanelSize : Self.panelSize
        let mouse = NSEvent.mouseLocation
        let screen = NSScreen.screens.first { $0.frame.contains(mouse) } ?? NSScreen.main
        guard let frame = screen?.visibleFrame else { return }

        var origin: NSPoint
        switch position {
        case "top":
            origin = NSPoint(x: frame.midX - size.width / 2, y: frame.maxY - size.height)
            model.alignment = .top
        case "left":
            origin = NSPoint(x: frame.minX, y: frame.midY - size.height / 2)
            model.alignment = .leading
        case "right":
            origin = NSPoint(x: frame.maxX - size.width, y: frame.midY - size.height / 2)
            model.alignment = .trailing
        case "cursor":
            origin = NSPoint(x: mouse.x - size.width / 2, y: mouse.y - size.height - 8)
            model.alignment = .top
        default:
            origin = NSPoint(x: frame.midX - size.width / 2, y: frame.minY)
            model.alignment = .bottom
        }
        origin.x = min(max(origin.x, frame.minX), frame.maxX - size.width)
        origin.y = min(max(origin.y, frame.minY), frame.maxY - size.height)
        panel.setFrame(NSRect(origin: origin, size: size), display: true)
    }

    static func scale(_ size: String) -> CGFloat {
        switch size {
        case "small": return 0.85
        case "large": return 1.3
        default: return 1
        }
    }

    /// One short line for an error, for the pill.
    static func reason(for error: Error) -> String {
        if let error = error as? FnSpeakError {
            switch error {
            case .Setup(let text), .Dictation(let text), .Storage(let text), .Meeting(let text): return reason(text)
            case .NeedsSpeechModel(let code): return OfflineModels.message(for: code)
            }
        }
        return reason(error.localizedDescription)
    }

    static func reason(_ text: String) -> String {
        let lower = text.lowercased()
        if lower.contains("model") && (lower.contains("no whisper") || lower.contains("not found")
            || lower.contains("no such file") || lower.contains("missing")) {
            return "Model not found"
        }
        let line = text.split(separator: "\n").first.map(String.init) ?? text
        return line.count > 70 ? String(line.prefix(67)) + "…" : line
    }
}

/// The panel never becomes key, so the first click has to count.
final class ClickThroughHostingView<Content: View>: NSHostingView<Content> {
    /// Where the resting pill is, top-left origin; empty when it can't be moved.
    var dragFrame: (() -> CGRect)?
    /// The card on the pill now, if any, so a press on one card is never
    /// a click on another that took its place before the release.
    var shownCard: (() -> UUID?)?
    /// Presses handed on to the buttons under them, for tests.
    private(set) var forwardedPresses = 0
    var dragMoved: (() -> Void)?
    var dragEnded: (() -> Void)?

    override func acceptsFirstMouse(for event: NSEvent?) -> Bool { true }

    /// Press anywhere on the pill and pull to move it. The press is followed
    /// here, in AppKit's own loop, which keeps getting the drag however far
    /// the pointer goes and wherever the window moves. A press that's let go
    /// without travelling is handed on as the click it was.
    override func mouseDown(with event: NSEvent) {
        let place = event.locationInWindow
        let point = CGPoint(x: place.x, y: bounds.height - place.y)
        guard let window, let frame = dragFrame?(), frame.width > 0, frame.contains(point) else {
            return super.mouseDown(with: event)
        }
        let start = NSEvent.mouseLocation
        let pressedCard = shownCard?()
        var dragging = false
        while let next = window.nextEvent(matching: [.leftMouseDragged, .leftMouseUp]) {
            if next.type == .leftMouseUp {
                if dragging { break }
                // Another card took the place of the one pressed: the
                // click was meant for that one, so it goes nowhere.
                guard shownCard?() == pressedCard else { return }
                // Never left the spot: put the release back and let the
                // button under it have the whole click.
                NSApp.postEvent(next, atStart: true)
                forwardedPresses += 1
                return super.mouseDown(with: event)
            }
            let mouse = NSEvent.mouseLocation
            if !dragging, Overlay.isDrag(from: start, to: mouse) {
                dragging = true
                NSCursor.closedHand.push()
            }
            if dragging { dragMoved?() }
        }
        NSCursor.pop()
        dragEnded?()
    }
}

private struct PillView: View {
    @ObservedObject var model: Overlay.Model
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    /// The idle pill is open as a menu.
    @State private var expanded: Bool
    @State private var hoverToken = 0
    @State private var menu: Overlay.PillMenu
    /// The menu button under the pointer.
    @State private var hoveredAction: String?
    /// Today's meetings are out beside the meeting button.
    @State private var agendaOpen: Bool
    @State private var agendaToken = 0

    /// `open`, `hovering` and `agenda` stand in for the pointer, for DevTools.
    init(model: Overlay.Model, open: Bool = false, hovering: String? = nil, agenda: Bool = false, choosing: String? = nil) {
        self.model = model
        _menu = State(initialValue: Overlay.PillMenu(choosing: choosing))
        _expanded = State(initialValue: open)
        _hoveredAction = State(initialValue: hovering)
        _agendaOpen = State(initialValue: agenda)
    }

    var body: some View {
        Group {
            if model.state == .idle, let confirmation = model.confirmation {
                confirmPill(confirmation)
            } else if model.state == .idle, let prompt = model.prompt {
                promptPill(prompt)
            } else if model.state == .idle {
                idlePill
            } else if case .meeting = model.state, let ask = model.endAsk {
                endAskPill(ask)
            } else if case .meeting(let since) = model.state {
                meetingPill(since: since)
            } else if model.state == .card, let card = model.card {
                cardPill(card)
            } else {
                pill
            }
        }
        .onPreferenceChange(PillFrameKey.self) { frame in
            model.hitFrame = frame
            model.hitFrameChanged?()
        }
        // A question takes the pill's place under the pointer; when it goes,
        // the menu starts fresh rather than with the last button still lit.
        .onChange(of: model.confirmation) { _, _ in
            hoveredAction = nil
            expanded = false
        }
        // A dictation or message took the pill over: choices don't wait for it.
        .onChange(of: model.state) { _, _ in menu.close() }
    }

    private var onSide: Bool { model.alignment == .leading || model.alignment == .trailing }

    /// At rest, a dim sliver along its edge of the screen. Under the pointer
    /// it opens into a small menu: a row at the top or bottom, a column on
    /// the left or right.
    private var idlePill: some View {
        Group {
            if expanded {
                if onSide {
                    VStack(spacing: 2 * model.scale) { menuButtons(labels: false) }
                } else {
                    HStack(spacing: 2 * model.scale) { menuButtons(labels: true) }
                }
            } else {
                // A drawn wave, not a symbol: a line stays crisp however low the pill is.
                SineWave()
                    .stroke(style: StrokeStyle(lineWidth: 1.3 * model.scale, lineCap: .round, lineJoin: .round))
                    .frame(width: 21 * model.scale, height: 2.5 * model.scale)
                    .rotationEffect(.degrees(onSide ? 90 : 0))
                    .frame(width: (onSide ? 2.5 : 21) * model.scale, height: (onSide ? 21 : 2.5) * model.scale)
                    .foregroundStyle(.white.opacity(0.6))
                    .padding(.horizontal, (onSide ? 4.25 : 12.5) * model.scale)
                    .padding(.vertical, (onSide ? 12.5 : 4.25) * model.scale)
            }
        }
        .padding(expanded ? 3 * model.scale : 0)
        .background(pillShape.fill(Color.black))
        .overlay(pillShape.strokeBorder(Color.white.opacity(0.9), lineWidth: 0.5))
        .modifier(AgendaSide(alignment: model.alignment, shown: expanded && agendaOpen, model: model) { expanded = false })
        // Resting on the meeting button brings out today's meetings. They
        // stay out while the pointer travels over to them, and go when it
        // lands on another button or leaves.
        .onChange(of: hoveredAction) { _, id in
            agendaToken += 1
            if id == "meeting" {
                let token = agendaToken
                DispatchQueue.main.asyncAfter(deadline: .now() + 0.25) {
                    if token == agendaToken { agendaOpen = true }
                }
            } else if id != nil {
                agendaOpen = false
            }
        }
        .onChange(of: expanded) { _, open in
            guard !open else { return }
            agendaOpen = false
            menu.close()
        }
        .animation(.easeOut(duration: 0.12), value: agendaOpen)
        // The pointer counts as on the pill a little way around it, and all
        // the way to the edge of the screen, so brushing its rim or the gap
        // beside it doesn't make it open and shut.
        .padding(hoverMargin)
        .contentShape(Rectangle())
        .reportsPillFrame()
        // The window tells us where the pointer is; hover tracking of its
        // own would stop the moment the window let clicks through.
        .onChange(of: model.pointerInside) { _, inside in hover(inside) }
        // Swinging round to a new edge, mid-drag.
        .rotationEffect(.degrees(model.turn))
        .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: model.alignment)
        .animation(.easeOut(duration: 0.12), value: expanded)
    }

    /// Recording a meeting: the same sliver in the same place, with a red
    /// dot on it. Under the pointer it opens to say how long it's been
    /// running. A click folds the meeting's dock in and out.
    private func meetingPill(since: Date) -> some View {
        let dot = Circle().fill(Color.red).frame(width: 6 * model.scale, height: 6 * model.scale)
        let wave = SineWave()
            .stroke(style: StrokeStyle(lineWidth: 1.3 * model.scale, lineCap: .round, lineJoin: .round))
            .frame(width: 13 * model.scale, height: 2.5 * model.scale)
            .rotationEffect(.degrees(onSide ? 90 : 0))
            .frame(width: (onSide ? 2.5 : 13) * model.scale, height: (onSide ? 13 : 2.5) * model.scale)
            .foregroundStyle(.white.opacity(0.75))
        let time = TimelineView(.periodic(from: since, by: 1)) { context in
            Text(Duration.seconds(max(0, context.date.timeIntervalSince(since)))
                .formatted(.time(pattern: .minuteSecond(padMinuteToLength: 1))))
                .monospacedDigit()
        }
        .font(.system(size: 11 * model.scale, weight: .medium))
        .foregroundStyle(.white)
        return Group {
            if onSide {
                VStack(spacing: 5 * model.scale) { dot; if expanded { time } else { wave } }
            } else {
                HStack(spacing: 5 * model.scale) { dot; if expanded { time } else { wave } }
            }
        }
        .padding(.horizontal, (expanded ? 8 : onSide ? 4.25 : 9) * model.scale)
        .padding(.vertical, (expanded ? 6 : onSide ? 9 : 4.25) * model.scale)
        .contentShape(Rectangle())
        .onTapGesture { model.openMeeting?() }
        .help("Show or fold away the meeting")
        .background(pillShape.fill(Color.black))
        .overlay(pillShape.strokeBorder(Color.white.opacity(0.9), lineWidth: 0.5))
        .padding(hoverMargin)
        .contentShape(Rectangle())
        .reportsPillFrame()
        .onChange(of: model.pointerInside) { _, inside in hover(inside) }
        // Swinging round to a new edge, mid-drag.
        .rotationEffect(.degrees(model.turn))
        .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: model.alignment)
        .animation(.easeOut(duration: 0.12), value: expanded)
    }

    private var pillShape: RoundedRectangle {
        RoundedRectangle(cornerRadius: (expanded ? 16 : 12) * model.scale, style: .continuous)
    }

    /// Room around the pill that still counts as hovering it: the gap to the
    /// screen edge on that side, and a wider band everywhere else.
    private var hoverMargin: EdgeInsets {
        let near = Overlay.edgeInset, far: CGFloat = 6
        return EdgeInsets(top: model.alignment == .top ? near : far,
                          leading: model.alignment == .leading ? near : far,
                          bottom: model.alignment == .bottom ? near : far,
                          trailing: model.alignment == .trailing ? near : far)
    }

    /// Opens at once and shuts after a beat, so the tracking area changing
    /// size under the pointer can't flick it open and shut.
    private func hover(_ inside: Bool) {
        hoverToken += 1
        if inside {
            expanded = true
            return
        }
        // Off the pill altogether, no button is under the pointer, whether
        // or not the button heard about it.
        hoveredAction = nil
        let token = hoverToken
        DispatchQueue.main.asyncAfter(deadline: .now() + (menu.isChoosing ? Overlay.PillMenu.choosingGrace : Overlay.PillMenu.grace)) {
            if token == hoverToken { expanded = false }
        }
    }

    /// Hover labels open away from the screen edge the pill is on.
    private var tipSide: KitTip.Side {
        switch model.alignment {
        case .leading: return .right
        case .trailing: return .left
        case .top: return .below
        default: return .above
        }
    }

    @ViewBuilder private func menuButtons(labels: Bool) -> some View {
        ForEach(menu.shown(model.actions)) { action in
            PillMenuButton(action: action, showsLabel: labels, scale: model.scale, tip: tipSide, hovered: $hoveredAction) {
                guard menu.click(action) == .run else { return agendaOpen = false }
                expanded = false
                action.run()
            }
        }
    }

    /// The idle pill with a meeting to offer, on two lines: a small heading
    /// with the dismiss button, then the call's icon and name beside a
    /// larger button to record it.
    private func promptPill(_ prompt: Overlay.MeetingPrompt) -> some View {
        let scale = model.scale
        let title = prompt.title.count > 30 ? String(prompt.title.prefix(29)) + "…" : prompt.title
        return twoLinePill {
            HStack(spacing: 6 * scale) {
                promptHeading(Overlay.MeetingPrompt.heading(detected: prompt.detected, when: prompt.when))
                Spacer(minLength: 0)
                Button { model.dismissPrompt?() } label: {
                    Image(systemName: "xmark").font(.system(size: 8.5 * scale, weight: .bold))
                        .frame(width: 16 * scale, height: 16 * scale)
                        .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .foregroundStyle(.white.opacity(0.55))
                .help("Not this one")
            }
        } body: {
            HStack(spacing: 8 * scale) {
                Group {
                    if let icon = prompt.icon {
                        Image(nsImage: icon).resizable().interpolation(.high).aspectRatio(contentMode: .fit)
                    } else {
                        // A call with no logo or app icon to show gets the plain camera, never its browser's icon.
                        Image(systemName: prompt.detected || prompt.service != nil ? ServiceLogo.glyphSymbol : "calendar")
                            .font(.system(size: 11 * scale))
                            .foregroundStyle(.white.opacity(0.7))
                    }
                }
                .frame(width: 18 * scale, height: 18 * scale)
                .help(prompt.service ?? "")
                Text(title)
                    .font(.system(size: 12.5 * scale, weight: .medium))
                    .lineLimit(1)
                Spacer(minLength: 4 * scale)
                recordButton(prompt.action) { model.promptAction?() }
            }
        }
    }

    /// The idle pill asking before it goes ahead: the reason on top, then
    /// the question with Cancel beside the button that does it.
    @ViewBuilder
    private func confirmPill(_ confirmation: Overlay.Confirmation) -> some View {
        if confirmation.brief {
            briefPill(confirmation)
        } else {
            twoLineConfirmPill(confirmation)
        }
    }

    /// The one-line card: what happened, and a small button to do something
    /// about it. The size and shape of the pill's other notes.
    private func briefPill(_ confirmation: Overlay.Confirmation) -> some View {
        let scale = model.scale
        let shape = Capsule()
        return HStack(spacing: 8 * scale) {
            Text(confirmation.heading).lineLimit(1).fixedSize()
            Button { model.answer(confirmation.id, go: true) } label: {
                HStack(spacing: 4 * scale) {
                    Image(systemName: confirmation.symbol)
                        .font(.system(size: 10 * scale, weight: .semibold))
                    Text(confirmation.action).lineLimit(1).fixedSize()
                }
                .foregroundStyle(.black)
                .padding(.horizontal, 8 * scale)
                .padding(.vertical, 3 * scale)
                .background(Capsule().fill(Color.white))
                .contentShape(Capsule())
            }
            .buttonStyle(.plain)
            // Its capsule reaches into the pill's padding rather than making
            // the pill taller.
            .padding(.vertical, -3 * scale)
            .padding(.trailing, -7 * scale)
        }
        .font(.system(size: 12 * scale, weight: .medium))
        .foregroundStyle(.white)
        .padding(.horizontal, 14 * scale)
        .padding(.vertical, 8 * scale)
        .background(shape.fill(Color.black))
        .overlay(shape.strokeBorder(Color.white.opacity(0.9), lineWidth: 0.5))
        .contentShape(shape)
        .reportsPillFrame()
        .padding(Overlay.edgeInset)
        .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: model.alignment)
    }

    private func twoLineConfirmPill(_ confirmation: Overlay.Confirmation) -> some View {
        let scale = model.scale
        return twoLinePill {
            // As tall as the meeting prompt's heading with its close button.
            promptHeading(confirmation.heading).frame(minHeight: 16 * scale)
        } body: {
            HStack(spacing: 8 * scale) {
                Image(systemName: confirmation.symbol)
                    .font(.system(size: 11 * scale))
                    .foregroundStyle(.white.opacity(0.7))
                    .frame(width: 18 * scale, height: 18 * scale)
                Text(confirmation.question)
                    .font(.system(size: 12.5 * scale, weight: .medium))
                    .lineLimit(1)
                    .fixedSize()
                Spacer(minLength: 0)
                Button { model.answer(confirmation.id, go: false) } label: {
                    Text(confirmation.cancel)
                        .font(.system(size: 12.5 * scale, weight: .medium))
                        .lineLimit(1).fixedSize()
                        .padding(.horizontal, 6 * scale)
                        .padding(.vertical, 6 * scale)
                        .contentShape(Capsule())
                }
                .buttonStyle(.plain)
                .foregroundStyle(.white.opacity(0.7))
                recordButton(confirmation.action) { model.answer(confirmation.id, go: true) }
            }
        }
    }

    /// The recording pill asking whether the meeting is over: the reason on
    /// top, then the question with Keep going beside the button that ends it.
    private func endAskPill(_ ask: Overlay.MeetingEndAsk) -> some View {
        let scale = model.scale
        return twoLinePill {
            promptHeading(ask.heading).frame(minHeight: 16 * scale)
        } body: {
            HStack(spacing: 8 * scale) {
                Circle().fill(Color.red).frame(width: 7 * scale, height: 7 * scale)
                    .frame(width: 18 * scale, height: 18 * scale)
                Text("Meeting over?")
                    .font(.system(size: 12.5 * scale, weight: .medium))
                    .lineLimit(1)
                    .fixedSize()
                Spacer(minLength: 0)
                Button { model.endAskKeepGoing?() } label: {
                    Text("Keep going")
                        .font(.system(size: 12.5 * scale, weight: .medium))
                        .lineLimit(1).fixedSize()
                        .padding(.horizontal, 6 * scale)
                        .padding(.vertical, 6 * scale)
                        .contentShape(Capsule())
                }
                .buttonStyle(.plain)
                .foregroundStyle(.white.opacity(0.7))
                .help("Carry on recording")
                Button { model.endAskEnd?() } label: {
                    Text("End")
                        .font(.system(size: 12.5 * scale, weight: .semibold))
                        .lineLimit(1).fixedSize()
                        .foregroundStyle(.black)
                        .padding(.horizontal, 14 * scale)
                        .padding(.vertical, 6 * scale)
                        .background(Capsule().fill(Color.white))
                        .contentShape(Capsule())
                }
                .buttonStyle(.plain)
                .help("Stop recording and write the summary")
            }
        }
    }

    private func promptHeading(_ text: String) -> some View {
        Text(text)
            .font(.system(size: 10.5 * model.scale, weight: .semibold))
            .foregroundStyle(.white.opacity(0.55))
    }

    /// The white button with a red dot that starts recording.
    private func recordButton(_ label: String, action: @escaping () -> Void) -> some View {
        let scale = model.scale
        return Button(action: action) {
            HStack(spacing: 5 * scale) {
                Circle().fill(Color.red).frame(width: 7 * scale, height: 7 * scale)
                Text(label).lineLimit(1).fixedSize()
            }
            .font(.system(size: 12.5 * scale, weight: .semibold))
            .foregroundStyle(.black)
            .padding(.horizontal, 12 * scale)
            .padding(.vertical, 6 * scale)
            .background(Capsule().fill(Color.white))
            .contentShape(Capsule())
        }
        .buttonStyle(.plain)
    }

    /// The black two-line card the prompts sit in, against the pill's edge.
    private func twoLinePill<Heading: View, Body: View>(@ViewBuilder heading: () -> Heading,
                                                         @ViewBuilder body: () -> Body) -> some View {
        let scale = model.scale
        let shape = RoundedRectangle(cornerRadius: 14 * scale, style: .continuous)
        return VStack(alignment: .leading, spacing: 4 * scale) {
            heading()
            body()
        }
        .foregroundStyle(.white)
        .padding(.leading, 12 * scale)
        .padding(.trailing, 8 * scale)
        .padding(.top, 7 * scale)
        .padding(.bottom, 9 * scale)
        .frame(minWidth: 220 * scale, alignment: .leading)
        .fixedSize()
        .background(shape.fill(Color.black))
        .overlay(shape.strokeBorder(Color.white.opacity(0.9), lineWidth: 0.5))
        .contentShape(shape)
        .reportsPillFrame()
        .padding(Overlay.edgeInset)
        .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: model.alignment)
    }

    private var pill: some View {
        HStack(spacing: 8 * model.scale) {
            switch model.state {
            case .listening(let handsFree):
                LevelBars(level: model.level, scale: model.scale)
                let layout = listeningLayout(handsFree: handsFree)
                switch layout.content {
                case .label(let text):
                    Text(text)
                case .words(let words):
                    liveWords(words, layout: layout)
                }
                if let hint = layout.hint {
                    Text(hint)
                        .font(.system(size: Overlay.ListeningLayout.hintFontSize(scale: model.scale), weight: .medium))
                        .foregroundStyle(.white.opacity(0.5))
                        .lineLimit(1)
                        .fixedSize()
                }
            case .working:
                PillSpinner(scale: model.scale)
                Text("Cleaning up")
            case .pasted:
                if model.pastedCopy {
                    // Pasted into an app that wouldn't say what has focus,
                    // before or after: it may not have landed.
                    Text("Pasted?")
                    pastedCopyButton
                } else {
                    Image(systemName: "checkmark.circle.fill").foregroundStyle(.green)
                    Text("Pasted")
                }
            case .message(let text):
                Text(text).lineLimit(2)
            case .error(let text):
                Image(systemName: "exclamationmark.triangle.fill").foregroundStyle(.yellow)
                Text(text).lineLimit(1)
            case .offline(let text):
                Image(systemName: "wifi.slash").foregroundStyle(.white.opacity(0.7))
                Text(text).lineLimit(2).fixedSize(horizontal: false, vertical: true)
                Button("Download") { model.getModels?() }
                    .buttonStyle(.plain)
                    .foregroundStyle(.white.opacity(0.6))
                    .underline()
            case .learned(let text):
                Image(systemName: "text.badge.checkmark").foregroundStyle(.white.opacity(0.7))
                Text(text).lineLimit(1)
                Button("Undo") { model.undo?() }
                .buttonStyle(.plain)
                .foregroundStyle(.white.opacity(0.6))
                .underline()
            case .hidden, .idle, .meeting, .card:
                EmptyView()
            }
        }
        .font(.system(size: 12 * model.scale, weight: .medium))
        .foregroundStyle(.white)
        .padding(.horizontal, 14 * model.scale)
        .padding(.vertical, 8 * model.scale)
        .background(pillBackground.fill(Color.black))
        .overlay(pillBackground.strokeBorder(Color.white.opacity(0.9), lineWidth: 0.5))
        .contentShape(pillBackground)
        .reportsPillFrame()
        .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: model.alignment)
        .padding(Overlay.edgeInset)
        .animation(.easeOut(duration: 0.12), value: model.state)
        // The pill's width follows the words as they come. A slow spring with
        // no bounce keeps its speed when the next word lands mid-move, so a
        // run of words reads as one unhurried glide and not a series of steps.
        .animation(reduceMotion ? nil : Overlay.pillGrowth, value: model.live)
    }
}

extension PillView {
    /// The pill opened up into the card, against the same edge, growing
    /// out from the spot the pill was in.
    fileprivate func cardPill(_ card: CopyBar.Model) -> some View {
        CopyBarView(model: card, scale: model.scale)
            .reportsPillFrame()
            .transition(.scale(scale: 0.2, anchor: growAnchor).combined(with: .opacity))
            .padding(Overlay.edgeInset)
            .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: model.alignment)
    }

    /// The edge the pill rests on, which the card grows from.
    private var growAnchor: UnitPoint {
        switch model.alignment {
        case .top: return .top
        case .leading: return .leading
        case .trailing: return .trailing
        default: return .bottom
        }
    }

    /// After a paste it couldn't be sure landed: one click puts the text on
    /// the clipboard, in case it went nowhere.
    fileprivate var pastedCopyButton: some View {
        Button { model.copyPasted?() } label: {
            HStack(spacing: 4 * model.scale) {
                Image(systemName: model.pastedCopied ? "checkmark" : "doc.on.doc")
                    .font(.system(size: 10 * model.scale, weight: .semibold))
                Text(model.pastedCopied ? "Copied" : "Copy")
            }
            .foregroundStyle(.white.opacity(model.pastedCopied ? 0.6 : 0.9))
            .padding(.horizontal, 7 * model.scale)
            .padding(.vertical, 2 * model.scale)
            .background(Capsule().fill(Color.white.opacity(model.pastedCopied ? 0.08 : 0.16)))
            .contentShape(Capsule())
        }
        .buttonStyle(.plain)
        .help("Copy the text, in case it didn't go in")
        // Its capsule reaches into the pill's padding rather than making
        // the pill taller.
        .padding(.vertical, -2 * model.scale)
        .padding(.trailing, -6 * model.scale)
    }

    /// A capsule, or a rounded card once there are words on two lines.
    fileprivate var pillBackground: RoundedRectangle {
        let words: Bool
        if case .listening = model.state { words = model.expectingWords || !model.live.isEmpty } else { words = false }
        return RoundedRectangle(cornerRadius: (words ? 14 : 100) * model.scale, style: .continuous)
    }

    fileprivate func listeningLayout(handsFree: Bool) -> Overlay.ListeningLayout {
        Overlay.ListeningLayout.make(expectingWords: model.expectingWords, live: model.live, handsFree: handsFree,
                                     hotkey: Preferences.shared.hotkey.displayName, scale: model.scale)
    }

    /// The words heard so far: settled ones in white, the rest dimmed until
    /// they settle, and a dimmed "…" before the first. On one line the text
    /// is as wide as its words, so the pill grows with them; past the full
    /// width it's two lines at most, ending at the latest word.
    fileprivate func liveWords(_ live: Overlay.LiveWords, layout: Overlay.ListeningLayout) -> some View {
        let gap = live.settled.isEmpty || live.pending.isEmpty ? "" : " "
        let oneLine = layout.lines == 1
        return (Text(live.settled + gap) + Text(live.pending).foregroundColor(.white.opacity(0.5)))
            .lineLimit(oneLine ? 1 : 2)
            .truncationMode(.head)
            .multilineTextAlignment(.leading)
            // The pill leads and the words follow: the text is laid out at its
            // full width at once (so it never wraps while the width catches
            // up) but shows only as far as the pill has grown. New words fade
            // in a beat after the pill starts to make room, and a word going
            // from dimmed to settled changes colour quietly; the words already
            // there hold still.
            .contentTransition(reduceMotion ? .identity : .interpolate)
            .animation(reduceMotion ? nil : Overlay.wordsFade, value: live)
            .fixedSize(horizontal: oneLine, vertical: true)
            .frame(width: layout.textWidth, alignment: .leading)
            .clipped()
            .accessibilityHidden(true)
    }
}

/// Two gentle cycles of a sine wave, edge to edge.
private struct SineWave: Shape {
    func path(in rect: CGRect) -> Path {
        var path = Path()
        let steps = 48
        for step in 0...steps {
            let t = CGFloat(step) / CGFloat(steps)
            let point = CGPoint(x: rect.minX + t * rect.width,
                                y: rect.midY - sin(t * 4 * .pi) * rect.height / 2)
            if step == 0 { path.move(to: point) } else { path.addLine(to: point) }
        }
        return path
    }
}

/// Where the pill is drawn, passed up so the window knows which part of
/// itself should take clicks.
private struct PillFrameKey: PreferenceKey {
    static var defaultValue = CGRect.zero
    static func reduce(value: inout CGRect, nextValue: () -> CGRect) {
        let next = nextValue()
        if next != .zero { value = next }
    }
}

private extension View {
    func reportsPillFrame() -> some View {
        background(GeometryReader { geometry in
            Color.clear.preference(key: PillFrameKey.self, value: geometry.frame(in: .global))
        })
    }
}

/// Puts today's meetings beside the pill, on the side facing into the
/// screen, as part of the pill so the pointer can travel onto them.
private struct AgendaSide: ViewModifier {
    let alignment: Alignment
    let shown: Bool
    @ObservedObject var model: Overlay.Model
    let close: () -> Void

    func body(content: Content) -> some View {
        let gap = 8 * model.scale
        let agenda = PillAgenda(model: model, close: close).transition(.opacity)
        if !shown {
            content
        } else if alignment == .top {
            VStack(spacing: gap) { content; agenda }
        } else if alignment == .leading {
            HStack(spacing: gap) { content; agenda }
        } else if alignment == .trailing {
            HStack(spacing: gap) { agenda; content }
        } else {
            VStack(spacing: gap) { agenda; content }
        }
    }
}

/// What's left of today's calendar: each meeting with when it starts. A
/// click on the row transcribes it (joining its call, when it has one);
/// under the pointer it shows a Join button for the call alone and a
/// Transcribe button.
private struct PillAgenda: View {
    @ObservedObject var model: Overlay.Model
    let close: () -> Void

    var body: some View {
        let scale = model.scale
        let shape = RoundedRectangle(cornerRadius: 14 * scale, style: .continuous)
        VStack(alignment: .leading, spacing: 2 * scale) {
            heading("Today")
            if !model.calendarConnected {
                PillAgendaRow(symbol: "calendar.badge.plus", when: nil, title: "Connect your calendar", scale: scale) {
                    close()
                    model.connectCalendar?()
                }
            } else if model.agenda.isEmpty {
                HStack(spacing: 7 * scale) {
                    Image(systemName: "calendar").font(.system(size: 11 * scale))
                    Text("Calendar clear for the day")
                }
                .font(.system(size: 12 * scale, weight: .medium))
                .foregroundStyle(.white.opacity(0.85))
                .padding(.horizontal, 8 * scale)
                .padding(.vertical, 5 * scale)
            } else {
                ForEach(model.agenda) { item in row(item) }
            }
            if model.calendarConnected, let later = model.later {
                // A hairline under today, then the next meeting on another day.
                Rectangle()
                    .fill(Color.white.opacity(0.14))
                    .frame(height: 0.5)
                    .padding(.horizontal, 8 * scale)
                    .padding(.vertical, 5 * scale)
                if let day = later.day { heading(day) }
                row(later)
            }
        }
        .padding(8 * scale)
        .frame(width: 236 * scale, alignment: .leading)
        .background(shape.fill(Color.black))
        .overlay(shape.strokeBorder(Color.white.opacity(0.9), lineWidth: 0.5))
    }

    private func heading(_ text: String) -> some View {
        Text(text)
            .font(.system(size: 10.5 * model.scale, weight: .semibold))
            .foregroundStyle(.white.opacity(0.55))
            .padding(.horizontal, 8 * model.scale)
            .padding(.bottom, 2 * model.scale)
    }

    private func row(_ item: Overlay.AgendaItem) -> some View {
        let actions = item.actions
        var buttons: [PillAgendaRow.Extra] = []
        if actions.join {
            let hint = item.service.map { "Join on \($0)" } ?? "Join the call"
            buttons.append(.init(id: "join", symbol: "video.fill", icon: item.icon, hint: hint, enabled: true) {
                close()
                item.run(.join)
            })
        }
        if actions.transcribe {
            let hint = actions.canTranscribe ? actions.transcribeLabel : "Already transcribing"
            buttons.append(.init(id: "transcribe", symbol: "record.circle", hint: hint, enabled: actions.canTranscribe) {
                close()
                item.run(actions.join && !actions.inCall ? .joinAndTranscribe : .transcribe)
            })
        }
        let hover = model.previewHover?.row == item.id ? model.previewHover : nil
        return PillAgendaRow(symbol: item.hasLink ? "video.fill" : nil, icon: item.icon, when: item.when, title: item.title,
                             scale: model.scale, help: Self.help(actions.click), extras: buttons,
                             hovering: hover != nil, hoveredExtra: hover?.button) {
            close()
            item.run(actions.click)
        }
    }

    private static func help(_ click: MeetingRowActions.Click) -> String {
        switch click {
        case .joinAndTranscribe: "Join and transcribe"
        case .transcribe: "Transcribe this meeting"
        case .join: "Join the call"
        case .showUpcoming: "Show upcoming meetings"
        }
    }
}

private struct PillAgendaRow: View {
    /// A small button at the end of the row, out while the pointer is on it.
    struct Extra: Identifiable {
        let id: String
        let symbol: String
        /// Drawn in place of the symbol: the app the call opens in.
        var icon: NSImage? = nil
        /// What it does, shown in place of the title while it's under the pointer.
        let hint: String
        let enabled: Bool
        let run: () -> Void
    }

    /// Trailing, for a meeting with a call link; leading, when there's no time to show.
    let symbol: String?
    var icon: NSImage? = nil
    let when: String?
    let title: String
    let scale: CGFloat
    /// The tooltip on the row itself.
    var help: String?
    var extras: [Extra] = []
    let run: () -> Void
    @State private var hovering: Bool
    @State private var hoveredExtra: String?

    /// `hovering` and `hoveredExtra` stand in for the pointer, for DevTools.
    init(symbol: String?, icon: NSImage? = nil, when: String?, title: String, scale: CGFloat, help: String? = nil,
         extras: [Extra] = [], hovering: Bool = false, hoveredExtra: String? = nil, run: @escaping () -> Void) {
        self.symbol = symbol
        self.icon = icon
        self.when = when
        self.title = title
        self.scale = scale
        self.help = help
        self.extras = extras
        self.run = run
        _hovering = State(initialValue: hovering)
        _hoveredExtra = State(initialValue: hoveredExtra)
    }

    var body: some View {
        let hint = extras.first { $0.id == hoveredExtra }?.hint
        HStack(spacing: 3 * scale) {
            Button(action: run) {
                HStack(spacing: 8 * scale) {
                    if let hint {
                        // Over a button, the time and title give way to what that button does.
                        Text(hint)
                            .font(.system(size: 12 * scale, weight: .medium))
                            .foregroundStyle(.white.opacity(0.8))
                            .lineLimit(1)
                    } else {
                        if let when {
                            Text(when)
                                .font(.system(size: 11 * scale, weight: .medium).monospacedDigit())
                                .foregroundStyle(.white.opacity(0.6))
                                .frame(width: 58 * scale, alignment: .leading)
                        } else if let symbol {
                            Image(systemName: symbol).font(.system(size: 11 * scale))
                        }
                        Text(title).font(.system(size: 12 * scale, weight: .medium)).lineLimit(1)
                    }
                    Spacer(minLength: 0)
                    if !(hovering && !extras.isEmpty), when != nil {
                        if let icon {
                            Image(nsImage: icon).resizable().interpolation(.high).frame(width: 14 * scale, height: 14 * scale)
                        } else if let symbol {
                            Image(systemName: symbol).font(.system(size: 9.5 * scale)).foregroundStyle(.white.opacity(0.6))
                        }
                    }
                }
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .help(help ?? "")
            if hovering {
                ForEach(extras) { extra in extraButton(extra) }
            }
        }
        // The buttons only come out under the pointer; VoiceOver gets them as actions on the row.
        .accessibilityActions {
            ForEach(extras.filter(\.enabled)) { extra in Button(extra.hint, action: extra.run) }
        }
        .foregroundStyle(.white)
        .padding(.leading, 8 * scale)
        .padding(.trailing, (hovering && !extras.isEmpty ? 3 : 8) * scale)
        .padding(.vertical, 5 * scale)
        .background(RoundedRectangle(cornerRadius: 9 * scale, style: .continuous).fill(Color.white.opacity(hovering ? 0.16 : 0)))
        .onHover { inside in
            hovering = inside
            if !inside { hoveredExtra = nil }
        }
    }

    private func extraButton(_ extra: Extra) -> some View {
        let lit = hoveredExtra == extra.id && extra.enabled
        return Button(action: extra.run) {
            Group {
                if let icon = extra.icon {
                    Image(nsImage: icon).resizable().interpolation(.high).frame(width: 13 * scale, height: 13 * scale)
                } else {
                    Image(systemName: extra.symbol).font(.system(size: 10.5 * scale, weight: .semibold))
                }
            }
            .frame(width: 24 * scale, height: 19 * scale)
            .background(RoundedRectangle(cornerRadius: 6 * scale, style: .continuous)
                .fill(Color.white.opacity(lit ? 0.3 : 0.12)))
            .opacity(extra.enabled ? 1 : 0.35)
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .disabled(!extra.enabled)
        // Sits in the row's padding, so the row is no taller with the buttons out.
        .padding(.vertical, -3 * scale)
        .onHover { inside in
            if inside { hoveredExtra = extra.id } else if hoveredExtra == extra.id { hoveredExtra = nil }
        }
        .help(extra.hint)
        .accessibilityLabel(extra.hint)
    }
}

/// One entry in the idle pill's menu: an icon, with its name beside it when
/// there's room for a row.
private struct PillMenuButton: View {
    let action: Overlay.PillAction
    let showsLabel: Bool
    let scale: CGFloat
    /// Where its hover label goes: the side facing into the screen.
    var tip: KitTip.Side = .above
    /// The one button in the menu under the pointer, shared so two labels
    /// can never be up at once.
    @Binding var hovered: String?
    let run: () -> Void
    private var hovering: Bool { hovered == action.id }

    var body: some View {
        Button(action: run) {
            HStack(spacing: 5 * scale) {
                Image(systemName: action.symbol)
                    .font(.system(size: 12 * scale, weight: .medium))
                    .frame(width: 16 * scale, height: 16 * scale)
                if showsLabel { Text(action.label).font(.system(size: 11.5 * scale, weight: .medium)).fixedSize() }
            }
            .foregroundStyle(.white.opacity(hovering ? 1 : 0.82))
            .padding(.horizontal, (showsLabel ? 9 : 6) * scale)
            .padding(.vertical, 6 * scale)
            .background(RoundedRectangle(cornerRadius: 13 * scale, style: .continuous).fill(Color.white.opacity(hovering ? 0.16 : 0)))
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .onHover { inside in
            if inside { hovered = action.id } else if hovered == action.id { hovered = nil }
        }
        // Out past the pill's rim, with air between.
        .kitTip(showsLabel ? action.hint : action.label, side: tip, onDark: true,
                key: showsLabel ? nil : action.key, gap: 12 * scale,
                // The meeting button brings out today's meetings in place of a label.
                active: hovering && action.id != "meeting")
        .accessibilityLabel(action.label)
    }
}

private struct LevelBars: View {
    let level: Float
    let scale: CGFloat

    var body: some View {
        HStack(spacing: 2 * scale) {
            ForEach(0..<5) { i in
                let threshold = Float(i) / 5
                Capsule()
                    .fill(Color.white.opacity(level > threshold ? 0.95 : 0.3))
                    .frame(width: 3 * scale, height: (6 + CGFloat(i % 3) * 4) * scale)
            }
        }
        .animation(.easeOut(duration: 0.08), value: level)
    }
}

/// The "Cleaning up" spinner. Drawn here in white, because the system one
/// follows the Mac's appearance and comes out dark grey on the black pill.
private struct PillSpinner: View {
    let scale: CGFloat
    private static let spokes = 8
    private static let fade: [Double] = [1.0, 0.82, 0.66, 0.52, 0.40, 0.31, 0.25, 0.22]

    var body: some View {
        TimelineView(.periodic(from: .now, by: 0.1)) { context in
            let step = Int(context.date.timeIntervalSinceReferenceDate * 10) % Self.spokes
            ZStack {
                ForEach(0..<Self.spokes, id: \.self) { index in
                    Capsule()
                        .fill(Color.white.opacity(Self.fade[(step - index + Self.spokes) % Self.spokes]))
                        .frame(width: 1.8 * scale, height: 4 * scale)
                        .offset(y: -4.6 * scale)
                        .rotationEffect(.degrees(Double(index) * 360 / Double(Self.spokes)))
                }
            }
            .frame(width: 14 * scale, height: 14 * scale)
        }
    }
}
