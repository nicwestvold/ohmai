#if DEBUG
import Foundation
import Testing
import OhmaiCore
@testable import OhmaiObserver

private let snapshot = #"{"version":1,"seq":0,"event":"snapshot","snapshot":{"version":1,"mode":"live","reports":[{"provider":"claude","coverage":"complete","sessions":[{"id":"one","pid":13,"activity":"waiting","turn":"unknown","liveness":"alive","cwd":"/demo"}]}]}}"#
private let ready = #"{"version":1,"seq":1,"event":"ready"}"#
private let heartbeat = #"{"version":1,"seq":2,"event":"heartbeat"}"#
private let empty = #"{"version":1,"seq":3,"event":"update","snapshot":{"version":1,"mode":"live","reports":[{"provider":"claude","coverage":"complete","sessions":[]}]}}"#

private func lines(_ values: String...) -> Data {
    Data((values.joined(separator: "\n") + "\n").utf8)
}

@Suite("CLI watch stream")
struct WatchStreamTests {
    @Test func requiresReadinessAndReplacesWholeSnapshot() throws {
        var parser = WatchStream(mode: "live", providers: [.claude])
        var frames = [WatchSnapshot?]()
        let data = lines(snapshot)
        try parser.read(data.prefix(22)) { frames.append($0) }
        try parser.read(data.dropFirst(22)) { frames.append($0) }
        #expect(frames.isEmpty)
        try parser.read(lines(ready, heartbeat, empty)) { frames.append($0) }
        try #require(frames.count == 3)
        #expect(frames[0]?.reports.first?.sessions.first?.id == "one")
        #expect(frames[1] == nil)
        #expect(frames[2]?.reports.first?.sessions.isEmpty == true)
    }

    @Test func rejectsGapsRestartsAndIncompatibleInputs() {
        for invalid in [
            lines(ready), lines(snapshot, heartbeat), lines(snapshot, ready, ready),
            lines(snapshot, ready, empty), lines(snapshot, ready, snapshot),
            lines(snapshot.replacingOccurrences(of: "live", with: "replay")),
            lines(snapshot.replacingOccurrences(of: "claude", with: "pi")),
            lines(snapshot.replacingOccurrences(of: #""version":1"#, with: #""version":2"#)),
            lines(snapshot, ready.replacingOccurrences(of: #""version":1"#, with: #""version":2"#)),
            lines("{"), lines(snapshot, ready, "bad")
        ] {
            var parser = WatchStream(mode: "live", providers: [.claude])
            #expect(throws: (any Error).self) { try parser.read(invalid) { _ in } }
        }
        var parser = WatchStream(mode: "live", providers: [.claude], limit: 10)
        #expect(throws: WatchStream.Failure.oversized) {
            try parser.read(Data(repeating: 1, count: 11)) { _ in }
        }
    }

    @Test func comparesProcessIdentitiesAndChecksCoverage() throws {
        var parser = WatchStream(mode: "live", providers: [.claude])
        var report: WatchSnapshot.Report?
        try parser.read(lines(snapshot, ready)) { report = $0?.reports.first }
        let row = try #require(report)
        let first = SessionKey(agent: .claude, sessionId: "one", pid: 13)
        let second = SessionKey(agent: .claude, sessionId: "one", pid: 14)
        let result = Comparison(agent: .claude, report: row, swift: [first: .waiting, second: .busy])
        #expect(result.matched == 1)
        #expect(result.swiftOnly == 1)
        #expect(Comparison(agent: .claude, report: row, swift: [first: .idle]).different == 1)
        for coverage in ["partial", "absent", "unavailable", "future"] {
            let missing = WatchSnapshot.Report(provider: "claude", coverage: coverage, sessions: [])
            let delta = Comparison(agent: .claude, report: missing, swift: [first: .waiting])
            #expect(!delta.complete)
            #expect(delta.swiftOnly == 0)
        }
    }

    @Test func openTurnIsNotAnActivityClaim() {
        let row = WatchSnapshot.Session(id: "test", pid: 17, activity: "unknown", turn: "open", liveness: "unknown")
        let report = WatchSnapshot.Report(provider: "codex", coverage: "complete", sessions: [row])
        let key = SessionKey(agent: .codex, sessionId: "test", pid: 0)
        let result = Comparison(agent: .codex, report: report, swift: [key: .busy])
        #expect(result.openTurns == 1)
        #expect(result.matched == 0)
        #expect(result.swiftOnly == 0)
        #expect(result.observerOnly == 0)
    }
}
#endif
