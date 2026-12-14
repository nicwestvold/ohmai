import Foundation
import Testing
import OhmaiAdapterSupport
import OhmaiCore
@testable import OhmaiPiAdapter

/// The adapter against a real scratch directory of synthetic status files.
@MainActor
@Suite("Status directory", .serialized)
struct StatusDirectoryTests {
    private let pid: Int32 = 4242
    private let other: Int32 = 5151
    private let start = Date(timeIntervalSinceNow: -600)

    private struct Inspector: ProcessInspector {
        var processes: [Int32: Date]
        func startTime(of pid: Int32) -> Date? { processes[pid] }
    }

    private struct Transcripts: TranscriptActivity {
        func lastWrite(for record: StatusRecord) -> Date? { .now }
    }

    private func record(pid: Int32, status: String) throws -> Data {
        let ms = start.timeIntervalSince1970 * 1000
        return try JSONSerialization.data(withJSONObject: [
            "v": 1, "pid": pid, "processStart": ms, "startedAt": ms, "status": status, "statusUpdatedAt": ms,
        ])
    }

    private func withDirectory(_ body: (URL) throws -> Void) throws {
        let root = FileManager.default.temporaryDirectory.appending(path: "ohmai-status-\(UUID().uuidString)")
        try FileManager.default.createDirectory(at: root, withIntermediateDirectories: true)
        defer {
            try? FileManager.default.setAttributes([.posixPermissions: 0o700], ofItemAtPath: root.path)
            try? FileManager.default.removeItem(at: root)
        }
        try body(root)
    }

    private func adapter(_ directory: URL, alive: [Int32]) -> (StatusDirectoryAdapter, () -> [ActivityEvent]) {
        let adapter = StatusDirectoryAdapter(
            name: "test", directory: directory, parse: PiStatusFile.parse,
            inspector: Inspector(processes: Dictionary(uniqueKeysWithValues: alive.map { ($0, start) })),
            transcripts: Transcripts())
        var events: [ActivityEvent] = []
        adapter.onEvents = { events += $0 }
        return (adapter, { defer { events = [] }; return events })
    }

    @Test func aRecordForAnotherProcessIsRejected() throws {
        try withDirectory { dir in
            // `5151.json` claims pid 4242, an unrelated live process.
            try record(pid: pid, status: "waiting").write(to: dir.appending(path: "\(other).json"))
            let (adapter, drain) = adapter(dir, alive: [pid, other])
            adapter.rescan()
            #expect(drain().isEmpty)
        }
    }

    @Test func aMatchingRecordIsAccepted() throws {
        try withDirectory { dir in
            try record(pid: pid, status: "waiting").write(to: dir.appending(path: "\(pid).json"))
            let (adapter, drain) = adapter(dir, alive: [pid])
            adapter.rescan()
            #expect(drain().map(\.activity) == [.waiting])
        }
    }

    @Test func anUnlistableDirectoryReleasesWithoutClaimingExit() throws {
        try withDirectory { dir in
            try record(pid: pid, status: "busy").write(to: dir.appending(path: "\(pid).json"))
            let (adapter, drain) = adapter(dir, alive: [pid])
            adapter.rescan()
            #expect(drain().map(\.activity) == [.busy])

            try FileManager.default.setAttributes([.posixPermissions: 0], ofItemAtPath: dir.path)
            adapter.rescan()
            let gone = drain()
            #expect(gone.map(\.activity) == [.gone])
            #expect(gone.map(\.reason) == [.unrecognized])
        }
    }

    @Test func aMissingDirectoryIsEmpty() throws {
        try withDirectory { dir in
            let (adapter, drain) = adapter(dir.appending(path: "absent"), alive: [pid])
            adapter.rescan()
            #expect(drain().isEmpty)
        }
    }
}
