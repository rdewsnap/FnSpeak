// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

#if FNSPEAK_TESTER
import SQLite3
import XCTest
@testable import FnSpeak

/// The tester build's problem report, run on a made-up data folder. Every
/// piece of text here is synthetic.
final class ProblemReportTests: XCTestCase {
    private var root: URL!
    private var sources: ProblemReport.Sources!
    private let now = Date()
    /// Kept open through a build, with rows still in its write-ahead log.
    private var liveHistory: OpaquePointer?

    /// Strings that stand for secrets: none may reach a report.
    private let secrets = ["CANARY-TOKEN-ID-1", "CANARY-WEBHOOK-2", "CANARY-PASSWORD-3", "CANARY-QUERY-4",
                           "abcdefghijklmnopBEARER", "sekritLOGTOKEN123", "sk-CANARYCANARYCANARY99", "cus_CANARYcanary1234",
                           "CANARYPASS5", "CANARYBEARER6xyz", "CANARYSYS7", "CANARYSYSTOKEN8abc"]

    override func setUpWithError() throws {
        let fm = FileManager.default
        root = fm.temporaryDirectory.appendingPathComponent("report-test-\(UUID().uuidString)", isDirectory: true)
        let data = root.appendingPathComponent("data", isDirectory: true)
        let logs = root.appendingPathComponent("logs", isDirectory: true)
        let crashes = root.appendingPathComponent("crashes", isDirectory: true)
        for folder in [data, logs, crashes] { try fm.createDirectory(at: folder, withIntermediateDirectories: true) }
        sources = ProblemReport.Sources(dataDirectory: data, logDirectory: logs, crashDirectories: [crashes])

        // Captures: one an hour ago, one two days ago, one ten days ago.
        try capture(id: "recent", at: now.addingTimeInterval(-3600), raw: "synthetic recent capture")
        try capture(id: "twodays", at: now.addingTimeInterval(-2 * 86400), raw: "synthetic two day capture")
        try capture(id: "old", at: now.addingTimeInterval(-10 * 86400), raw: "synthetic old capture")

        // History, written through a connection that stays open in WAL mode.
        try openHistory(data.appendingPathComponent("history.db"))

        try makeNotes(data.appendingPathComponent("notes.db"))

        try fm.createDirectory(at: data.appendingPathComponent("Diagnostics"), withIntermediateDirectories: true)
        try write("speaker scores, synthetic", to: data.appendingPathComponent("Diagnostics/speakers-meeting-1.txt"))
        try fm.createDirectory(at: data.appendingPathComponent("Models"), withIntermediateDirectories: true)
        try write("pretend model weights", to: data.appendingPathComponent("Models/model.gguf"))
        try write("{\"packs\":[]}", to: data.appendingPathComponent("word-packs.json"))

        try write("2026-01-01 [INFO] start\n2026-01-01 [INFO] Authorization: Bearer abcdefghijklmnopBEARER\n2026-01-01 [INFO] url?token=sekritLOGTOKEN123&x=1\nkey sk-CANARYCANARYCANARY99 customer cus_CANARYcanary1234\ntokens=4096 prompt\nServer check failed for https://admin:CANARYPASS5@my.host/v1\n",
                  to: logs.appendingPathComponent("fnspeak.log"))
        // Not valid UTF-8: still scrubbed, never copied raw.
        var older = Data("older log\nAuthorization: Bearer CANARYBEARER6xyz\n".utf8)
        older.append(contentsOf: [0xFF, 0xFE, 0x0A])
        try older.write(to: logs.appendingPathComponent("fnspeak.log.1"))

        try write("recent crash", to: crashes.appendingPathComponent("FnSpeak-2026-01-01-000000.ips"))
        let old = crashes.appendingPathComponent("FnSpeak-2025-01-01-000000.ips")
        try write("old crash", to: old)
        try fm.setAttributes([.modificationDate: now.addingTimeInterval(-30 * 86400)], ofItemAtPath: old.path)
        try write("someone else's crash", to: crashes.appendingPathComponent("OtherApp-2026-01-01.ips"))
    }

    override func tearDownWithError() throws {
        sqlite3_close(liveHistory)
        liveHistory = nil
        try? FileManager.default.removeItem(at: root)
    }

    // MARK: - Tests

    func testTheWeekKeepsRecentFilesAndLeavesOlderOnesOut() throws {
        let out = try build(since: now.addingTimeInterval(-7 * 86400))
        let files = relativeFiles(out)

        XCTAssertTrue(files.contains { $0.hasSuffix("/recent.flac") })
        XCTAssertTrue(files.contains { $0.hasSuffix("/twodays.flac") })
        XCTAssertFalse(files.contains { $0.hasSuffix("/old.flac") })
        let captures = try read(out, "captures/dictations.txt")
        XCTAssertTrue(captures.contains("synthetic recent capture"))
        XCTAssertFalse(captures.contains("synthetic old capture"))

        let history = try read(out, "history/dictations.txt")
        XCTAssertTrue(history.contains("synthetic recent history"))
        XCTAssertFalse(history.contains("synthetic old history"))

        let meetings = files.filter { $0.hasPrefix("meetings/") && !$0.hasPrefix("meetings/diagnostics/") }
        XCTAssertEqual(meetings.count, 1, "\(meetings)")
        let meeting = try read(out, try XCTUnwrap(meetings.first))
        XCTAssertTrue(meeting.contains("Synthetic standup"))
        XCTAssertTrue(meeting.contains("Speaker 2: synthetic cleaned words"))
        XCTAssertTrue(meeting.contains("heard: synthetic raw words"))
        XCTAssertTrue(meeting.contains("synthetic summary"))

        let notes = try read(out, "notes/notes.txt")
        XCTAssertTrue(notes.contains("synthetic recent note"))
        XCTAssertFalse(notes.contains("synthetic old note"))

        XCTAssertTrue(files.contains("crash-reports/FnSpeak-2026-01-01-000000.ips"))
        XCTAssertFalse(files.contains("crash-reports/FnSpeak-2025-01-01-000000.ips"))
        XCTAssertFalse(files.contains { $0.contains("OtherApp") })

        // Always in whole, whatever the range.
        XCTAssertTrue(files.contains("meetings/diagnostics/speakers-meeting-1.txt"))
        XCTAssertTrue(files.contains("logs/fnspeak.log.1"))
        XCTAssertTrue(files.contains("databases/history.db"))
        XCTAssertTrue(files.contains("data/word-packs.json"))
        // Models are listed, never copied.
        XCTAssertFalse(files.contains { $0.contains("model.gguf") && !$0.hasSuffix("folder-listing.txt") })
        XCTAssertTrue(try read(out, "data/folder-listing.txt").contains("model.gguf"))
    }

    func testTheDayLeavesOutTheTwoDayOldCapture() throws {
        let out = try build(since: now.addingTimeInterval(-86400))
        let files = relativeFiles(out)
        XCTAssertTrue(files.contains { $0.hasSuffix("/recent.flac") })
        XCTAssertFalse(files.contains { $0.hasSuffix("/twodays.flac") })
    }

    func testEverythingIncludesTheOldOnes() throws {
        let out = try build(since: nil)
        let files = relativeFiles(out)
        XCTAssertTrue(files.contains { $0.hasSuffix("/old.flac") })
        XCTAssertTrue(try read(out, "history/dictations.txt").contains("synthetic old history"))
        XCTAssertTrue(files.contains("crash-reports/FnSpeak-2025-01-01-000000.ips"))
        XCTAssertEqual(files.filter { $0.hasPrefix("meetings/") && !$0.hasPrefix("meetings/diagnostics/") }.count, 2)
    }

    /// Rows still in the write-ahead log of a database the app has open
    /// make it into the copy.
    func testTheDatabaseCopyHasRowsStillInTheWriteAheadLog() throws {
        XCTAssertTrue(FileManager.default.fileExists(atPath: sources.dataDirectory.appendingPathComponent("history.db-wal").path))
        let out = try build(since: nil)
        let copy = try ReportSQLite(out.appendingPathComponent("databases/history.db"))
        XCTAssertEqual(copy.rows("SELECT count(*) FROM dictations").first?.int(0), 2)
    }

    func testNoSecretReachesAnyFile() throws {
        let out = try build(since: nil)
        for path in relativeFiles(out) {
            let bytes = try Data(contentsOf: out.appendingPathComponent(path))
            let text = String(decoding: bytes, as: UTF8.self)
            for secret in secrets {
                XCTAssertFalse(text.contains(secret), "\(secret) is in \(path)")
            }
        }
        let stored = try json(out, "settings/stored.json")
        XCTAssertEqual(stored["accountTokenId"] as? String, "set")
        XCTAssertEqual(stored["webhookURL"] as? String, "set")
        XCTAssertEqual(stored["refreshToken"] as? String, "not set")
        XCTAssertEqual(stored["onboarded"] as? Bool, true, "ordinary settings are kept as they are")
        XCTAssertEqual(stored["customBaseURL"] as? String, "https://example.com/v1?[removed]")
        let effective = try json(out, "settings/effective.json")
        XCTAssertEqual(effective["apiKey"] as? String, "set")
        XCTAssertEqual(effective["accountToken"] as? String, "not set")
        XCTAssertEqual((effective["hotkey"] as? [String: Any])?["keyCode"] as? Int, 63)
        // The log keeps what isn't a secret.
        let log = try read(out, "logs/fnspeak.log")
        XCTAssertTrue(log.contains("Bearer [removed]"))
        XCTAssertTrue(log.contains("tokens=4096"), "numbers aren't tokens")
        XCTAssertTrue(log.contains("https://[removed]@my.host/v1"))
        XCTAssertTrue(try read(out, "logs/fnspeak.log.1").contains("older log"))
        XCTAssertTrue(try read(out, "system.txt").contains("Server: https://[removed]@example.com"))
    }

    func testTheReadmeListsEveryFileWithItsSize() throws {
        let out = try build(since: now.addingTimeInterval(-7 * 86400))
        let readme = try read(out, "README.txt")
        XCTAssertTrue(readme.hasPrefix(ProblemReport.heading))
        XCTAssertTrue(readme.contains("Never included: API keys"))
        XCTAssertTrue(readme.contains("Models"), "what was left out for size is listed")
        let files = relativeFiles(out).filter { $0 != "README.txt" }
        for path in files {
            XCTAssertTrue(readme.contains("  \(path)\n"), "README doesn't list \(path)")
        }
        // And nothing it lists is missing, or extra (no stray -wal files).
        XCTAssertFalse(files.contains { $0.hasSuffix("-wal") || $0.hasSuffix("-shm") })
        XCTAssertEqual(try ProblemReport.build(sources, snapshot: snapshot(), since: nil, into: fresh()).filter { $0.path != "README.txt" }.count,
                       relativeFiles(try build(since: nil)).filter { $0 != "README.txt" }.count)
    }

    func testMakeSavesAZipWithTheReportFolderInside() throws {
        let destination = ProblemReport.defaultDestination(in: root, at: now)
        XCTAssertTrue(destination.lastPathComponent.hasPrefix("FnSpeak-report-"))
        let bytes = try ProblemReport.make(sources, snapshot: snapshot(), since: nil, destination: destination)
        XCTAssertGreaterThan(bytes, 0)
        let unpacked = try fresh()
        let ditto = Process()
        ditto.executableURL = URL(fileURLWithPath: "/usr/bin/ditto")
        ditto.arguments = ["-x", "-k", destination.path, unpacked.path]
        try ditto.run()
        ditto.waitUntilExit()
        let top = destination.deletingPathExtension().lastPathComponent
        XCTAssertTrue(FileManager.default.fileExists(atPath: unpacked.appendingPathComponent("\(top)/README.txt").path))
        // Only the report's own files: no ._ metadata files beside them.
        let listing = Process()
        listing.executableURL = URL(fileURLWithPath: "/usr/bin/zipinfo")
        listing.arguments = ["-1", destination.path]
        let pipe = Pipe()
        listing.standardOutput = pipe
        try listing.run()
        let names = String(decoding: pipe.fileHandleForReading.readDataToEndOfFile(), as: UTF8.self)
        listing.waitUntilExit()
        XCTAssertFalse(names.contains("/._"), "metadata files in the zip")
        XCTAssertFalse(names.contains("__MACOSX"), "metadata files in the zip")
        // A second report the same minute gets its own name.
        XCTAssertNotEqual(ProblemReport.defaultDestination(in: root, at: now), destination)
    }

    func testTheEstimateCountsOnlyCapturesInRange() {
        let week = ProblemReport.estimate(sources, since: now.addingTimeInterval(-7 * 86400))
        let everything = ProblemReport.estimate(sources, since: nil)
        let weekCaptures = week.first { $0.title == "Dictation captures" }
        let allCaptures = everything.first { $0.title == "Dictation captures" }
        // Index files plus audio: two days' worth against three.
        XCTAssertEqual(weekCaptures?.files, 2 + 2)
        XCTAssertEqual(allCaptures?.files, 3 + 3)
        XCTAssertEqual(everything.first { $0.title == "Crash reports" }?.files, 2)
    }

    /// A file that can't be read is listed in the README, and the report
    /// is still made.
    func testAnUnreadableFileDoesNotStopTheReport() throws {
        let locked = sources.crashDirectories[0].appendingPathComponent("FnSpeak-locked.ips")
        try write("locked crash", to: locked)
        try FileManager.default.setAttributes([.posixPermissions: 0o000], ofItemAtPath: locked.path)
        defer { try? FileManager.default.setAttributes([.posixPermissions: 0o600], ofItemAtPath: locked.path) }
        let out = try build(since: nil)
        XCTAssertFalse(relativeFiles(out).contains("crash-reports/FnSpeak-locked.ips"))
        let readme = try read(out, "README.txt")
        XCTAssertTrue(readme.contains("Couldn't be read"))
        XCTAssertTrue(readme.contains("FnSpeak-locked.ips"))
    }

    func testSecretKeysAreRecognised() {
        for key in ["accountTokenId", "apiKey", "webhookSecret", "webhookURL", "password", "stripeCustomer", "refresh_token", "capture.authCookie"] {
            XCTAssertTrue(ProblemReport.isSecretKey(key), key)
        }
        for key in ["onboarded", "hotkeyPreset", "customHotkeyKeyCode", "keepFnKey", "microphoneId", "serverURL", "accountEmail"] {
            XCTAssertFalse(ProblemReport.isSecretKey(key), key)
        }
    }

    // MARK: - Fixtures

    private func build(since: Date?) throws -> URL {
        let out = try fresh()
        try ProblemReport.build(sources, snapshot: snapshot(), since: since, into: out)
        return out
    }

    private func fresh() throws -> URL {
        let url = root.appendingPathComponent("out-\(UUID().uuidString)", isDirectory: true)
        try FileManager.default.createDirectory(at: url, withIntermediateDirectories: true)
        return url
    }

    private func snapshot() -> ProblemReport.Snapshot {
        ProblemReport.Snapshot(
            note: "synthetic note: the pill froze",
            storedSettings: [
                "onboarded": true,
                "accountTokenId": "CANARY-TOKEN-ID-1",
                "webhookURL": "https://hooks.example.com/services/CANARY-WEBHOOK-2",
                "refreshToken": "",
                "customBaseURL": "https://user:CANARY-PASSWORD-3@example.com/v1?key=CANARY-QUERY-4",
            ],
            effectiveSettings: [
                "apiKey": true,
                "accountToken": false,
                "hotkey": ["keyCode": 63, "modifiers": 0, "name": "Fn"] as [String: Any],
            ],
            system: "synthetic system summary\nServer: https://u:CANARYSYS7@example.com/?token=CANARYSYSTOKEN8abc\n",
            createdAt: now)
    }

    private func capture(id: String, at date: Date, raw: String) throws {
        var calendar = Calendar(identifier: .gregorian)
        calendar.timeZone = .current
        let c = calendar.dateComponents([.year, .month, .day], from: date)
        let day = String(format: "%04d-%02d-%02d", c.year!, c.month!, c.day!)
        let folder = sources.dataDirectory.appendingPathComponent("Capture/\(day)", isDirectory: true)
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        let stamp = ISO8601DateFormatter().string(from: date)
        let line = #"{"schema":1,"id":"\#(id)","created_at":"\#(stamp)","audio":"\#(id).flac","audio_ms":1000,"app":{"bundle_id":"com.example.app"},"delivery":"pasted","text":{"raw":"\#(raw)","final":"\#(raw)."},"cleanup":{"outcome":"used"},"timings":{"release_to_text_ms":500}}"#
        let index = folder.appendingPathComponent("index.jsonl")
        let existing = (try? String(contentsOf: index, encoding: .utf8)) ?? ""
        try write(existing + line + "\n", to: index)
        try write("fLaC synthetic audio \(id)", to: folder.appendingPathComponent("\(id).flac"))
    }

    private func openHistory(_ url: URL) throws {
        XCTAssertEqual(sqlite3_open(url.path, &liveHistory), SQLITE_OK)
        try run(liveHistory, "PRAGMA journal_mode = WAL")
        try run(liveHistory, "PRAGMA wal_autocheckpoint = 0")
        try run(liveHistory, "CREATE TABLE dictations (id INTEGER PRIMARY KEY, created_at INTEGER NOT NULL, app_id TEXT NOT NULL, raw TEXT NOT NULL, text TEXT NOT NULL, mode TEXT NOT NULL, duration_ms INTEGER NOT NULL)")
        let recent = Int64(now.timeIntervalSince1970) - 3600
        let old = Int64(now.timeIntervalSince1970) - 10 * 86400
        try run(liveHistory, "INSERT INTO dictations (created_at, app_id, raw, text, mode, duration_ms) VALUES (\(old), 'com.example.app', 'synthetic old history', 'Synthetic old history.', 'local', 900)")
        try run(liveHistory, "INSERT INTO dictations (created_at, app_id, raw, text, mode, duration_ms) VALUES (\(recent), 'com.example.app', 'synthetic recent history', 'Synthetic recent history.', 'local', 800)")
    }

    private func makeNotes(_ url: URL) throws {
        var db: OpaquePointer?
        XCTAssertEqual(sqlite3_open(url.path, &db), SQLITE_OK)
        defer { sqlite3_close(db) }
        try run(db, """
            CREATE TABLE meetings (id INTEGER PRIMARY KEY, started_at INTEGER NOT NULL, ended_at INTEGER, title TEXT NOT NULL,
                calendar_event_id TEXT, participants_json TEXT NOT NULL DEFAULT '[]', status TEXT NOT NULL, summary_md TEXT,
                action_items_json TEXT, raw_transcript_md TEXT, notes_md TEXT);
            CREATE TABLE segments (id INTEGER PRIMARY KEY, meeting_id INTEGER NOT NULL, started_ms INTEGER NOT NULL, ended_ms INTEGER NOT NULL,
                speaker TEXT NOT NULL, raw TEXT NOT NULL, text TEXT NOT NULL);
            CREATE TABLE speaker_names (meeting_id INTEGER NOT NULL, label TEXT NOT NULL, name TEXT NOT NULL, PRIMARY KEY (meeting_id, label));
            CREATE TABLE notes (id INTEGER PRIMARY KEY, created_at INTEGER NOT NULL, updated_at INTEGER NOT NULL, title TEXT NOT NULL,
                body_md TEXT NOT NULL, source TEXT NOT NULL, meeting_id INTEGER, tags_json TEXT NOT NULL DEFAULT '[]', pinned INTEGER NOT NULL DEFAULT 0);
            """)
        let recent = Int64(now.timeIntervalSince1970) - 7200
        let old = Int64(now.timeIntervalSince1970) - 20 * 86400
        try run(db, "INSERT INTO meetings VALUES (1, \(recent), \(recent + 600), 'Synthetic standup', NULL, '[\"A\",\"B\"]', 'done', 'synthetic summary', '[]', NULL, NULL)")
        try run(db, "INSERT INTO meetings VALUES (2, \(old), \(old + 600), 'Synthetic old meeting', NULL, '[]', 'done', NULL, NULL, NULL, NULL)")
        try run(db, "INSERT INTO segments (meeting_id, started_ms, ended_ms, speaker, raw, text) VALUES (1, 0, 4000, 'Me', 'synthetic same words', 'synthetic same words')")
        try run(db, "INSERT INTO segments (meeting_id, started_ms, ended_ms, speaker, raw, text) VALUES (1, 65000, 70000, 'Speaker 2', 'synthetic raw words', 'synthetic cleaned words')")
        try run(db, "INSERT INTO notes VALUES (1, \(recent), \(recent), 'Recent', 'synthetic recent note', 'quick', NULL, '[]', 0)")
        try run(db, "INSERT INTO notes VALUES (2, \(old), \(old), 'Old', 'synthetic old note', 'quick', NULL, '[]', 0)")
    }

    private func run(_ db: OpaquePointer?, _ sql: String) throws {
        // One statement at a time, through prepare and step.
        var rest = sql
        while !rest.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
            var statement: OpaquePointer?
            var tail: UnsafePointer<CChar>?
            let consumed: Int = try rest.withCString { start in
                guard sqlite3_prepare_v2(db, start, -1, &statement, &tail) == SQLITE_OK else {
                    throw NSError(domain: "sqlite", code: 1, userInfo: [NSLocalizedDescriptionKey: String(cString: sqlite3_errmsg(db))])
                }
                return tail.map { $0 - start } ?? strlen(start)
            }
            if let statement {
                while sqlite3_step(statement) == SQLITE_ROW {}
                sqlite3_finalize(statement)
            }
            rest = String(rest.utf8.dropFirst(consumed)) ?? ""
        }
    }

    private func write(_ text: String, to url: URL) throws {
        try Data(text.utf8).write(to: url)
    }

    private func read(_ out: URL, _ path: String) throws -> String {
        try String(contentsOf: out.appendingPathComponent(path), encoding: .utf8)
    }

    private func json(_ out: URL, _ path: String) throws -> [String: Any] {
        let data = try Data(contentsOf: out.appendingPathComponent(path))
        return try XCTUnwrap(JSONSerialization.jsonObject(with: data) as? [String: Any])
    }

    private func relativeFiles(_ out: URL) -> [String] {
        var files: [String] = []
        guard let walker = FileManager.default.enumerator(at: out, includingPropertiesForKeys: nil) else { return [] }
        for case let file as URL in walker {
            var dir: ObjCBool = false
            guard FileManager.default.fileExists(atPath: file.path, isDirectory: &dir), !dir.boolValue else { continue }
            files.append(String(file.resolvingSymlinksInPath().path.dropFirst(out.resolvingSymlinksInPath().path.count + 1)))
        }
        return files.sorted()
    }
}
#endif
