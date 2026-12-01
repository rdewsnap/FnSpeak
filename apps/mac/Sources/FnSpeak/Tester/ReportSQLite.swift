// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

#if FNSPEAK_TESTER
import Foundation
import SQLite3

/// Just enough SQLite for the problem report: a consistent copy of a live
/// database, and reading rows back out of the copy as text.
final class ReportSQLite {
    struct SQLiteError: LocalizedError {
        let message: String
        var errorDescription: String? { message }
    }

    /// One result row; columns read by index.
    struct Row {
        fileprivate let values: [Value]

        fileprivate enum Value {
            case null, int(Int64), real(Double), text(String)
        }

        func isNull(_ i: Int) -> Bool {
            guard i < values.count else { return true }
            if case .null = values[i] { return true }
            return false
        }

        func int(_ i: Int) -> Int64 {
            guard i < values.count else { return 0 }
            switch values[i] {
            case .int(let v): return v
            case .real(let v): return Int64(v)
            case .text(let v): return Int64(v) ?? 0
            case .null: return 0
            }
        }

        func text(_ i: Int) -> String {
            guard i < values.count else { return "" }
            switch values[i] {
            case .int(let v): return String(v)
            case .real(let v): return String(v)
            case .text(let v): return v
            case .null: return ""
            }
        }
    }

    private var db: OpaquePointer?

    /// Opens `url` read-only.
    init(_ url: URL) throws {
        guard sqlite3_open_v2(url.path, &db, SQLITE_OPEN_READONLY, nil) == SQLITE_OK else {
            let message = db.map { String(cString: sqlite3_errmsg($0)) } ?? "can't open"
            sqlite3_close(db)
            throw SQLiteError(message: message)
        }
        sqlite3_busy_timeout(db, 2000)
    }

    deinit { sqlite3_close(db) }

    /// A consistent snapshot of `source`, including whatever is still in its
    /// write-ahead log, as one self-contained file at `target`. The app can
    /// keep writing meanwhile: VACUUM INTO reads inside one transaction.
    static func consistentCopy(of source: URL, to target: URL) throws {
        try? FileManager.default.removeItem(at: target)
        let source = try ReportSQLite(source)
        var statement: OpaquePointer?
        guard sqlite3_prepare_v2(source.db, "VACUUM INTO ?", -1, &statement, nil) == SQLITE_OK else {
            throw SQLiteError(message: String(cString: sqlite3_errmsg(source.db)))
        }
        defer { sqlite3_finalize(statement) }
        let transient = unsafeBitCast(-1, to: sqlite3_destructor_type.self)
        sqlite3_bind_text(statement, 1, target.path, -1, transient)
        guard sqlite3_step(statement) == SQLITE_DONE else {
            throw SQLiteError(message: String(cString: sqlite3_errmsg(source.db)))
        }
        // The copy keeps the WAL flag; make it a plain file so reading it
        // later leaves no -wal or -shm beside it in the report.
        var copy: OpaquePointer?
        defer {
            sqlite3_close(copy)
            for suffix in ["-wal", "-shm"] { try? FileManager.default.removeItem(atPath: target.path + suffix) }
        }
        guard sqlite3_open_v2(target.path, &copy, SQLITE_OPEN_READWRITE, nil) == SQLITE_OK else { return }
        var pragma: OpaquePointer?
        if sqlite3_prepare_v2(copy, "PRAGMA journal_mode = DELETE", -1, &pragma, nil) == SQLITE_OK {
            while sqlite3_step(pragma) == SQLITE_ROW {}
        }
        sqlite3_finalize(pragma)
    }

    /// The rows of `sql`, with `bindings` for its `?` parameters. A query
    /// that fails (an older database without a table) gives no rows.
    func rows(_ sql: String, _ bindings: Int64...) -> [Row] {
        var statement: OpaquePointer?
        guard sqlite3_prepare_v2(db, sql, -1, &statement, nil) == SQLITE_OK else { return [] }
        defer { sqlite3_finalize(statement) }
        for (index, value) in bindings.enumerated() {
            sqlite3_bind_int64(statement, Int32(index + 1), value)
        }
        var rows: [Row] = []
        while sqlite3_step(statement) == SQLITE_ROW {
            let count = sqlite3_column_count(statement)
            var values: [Row.Value] = []
            for column in 0..<count {
                switch sqlite3_column_type(statement, column) {
                case SQLITE_INTEGER: values.append(.int(sqlite3_column_int64(statement, column)))
                case SQLITE_FLOAT: values.append(.real(sqlite3_column_double(statement, column)))
                case SQLITE_NULL: values.append(.null)
                default:
                    if let text = sqlite3_column_text(statement, column) {
                        values.append(.text(String(cString: text)))
                    } else {
                        values.append(.null)
                    }
                }
            }
            rows.append(Row(values: values))
        }
        return rows
    }
}
#endif
