import Foundation
import OhmaiCore

/// Only session metadata crosses this boundary. The menu displays the project basename.
public struct WatchSnapshot: Decodable, Sendable {
    let version: Int
    let mode: String
    var reports: [Report]
    var checked_at_ms: Int64?

    struct Report: Decodable, Sendable {
        let provider: String
        let coverage: String
        var sessions: [Session]
    }

    struct Session: Decodable, Sendable {
        let id: String
        let pid: Int32?
        let activity: String
        let turn: String
        let liveness: String
        var cwd: String?
        var background: Bool?
        var activity_since_ms: Int64?
        var last_evidence_at_ms: Int64?
    }
}

/// One decoder per child. Only a complete, consecutive stream can publish observations.
struct WatchStream {
    enum Failure: Error { case invalidStream, oversized }
    enum Event: String, Decodable { case snapshot, ready, heartbeat, update }
    private struct Envelope: Decodable {
        let version: Int
        let seq: UInt64
        let event: Event
        let snapshot: WatchSnapshot?
    }

    let mode: String
    let providers: Set<Agent>
    let limit: Int
    private var sequence: UInt64 = 0
    private var initial: WatchSnapshot?
    private var buffer = Data()
    private var activity: TranscriptWrites?

    init(mode: String, providers: Set<Agent>, limit: Int = 8 * 1024 * 1024, home: URL? = nil) {
        self.activity = home.map(TranscriptWrites.init)
        self.mode = mode
        self.providers = providers
        self.limit = limit
    }

    /// A nil snapshot means a heartbeat. It never changes the age of session evidence.
    mutating func read(_ chunk: Data, emit: (WatchSnapshot?) -> Void) throws {
        var start = chunk.startIndex
        while start < chunk.endIndex {
            let end = chunk[start...].firstIndex(of: 10) ?? chunk.endIndex
            guard end - start <= limit - buffer.count else { throw Failure.oversized }
            buffer.append(chunk[start..<end])
            guard end < chunk.endIndex else { return }
            let frame = try JSONDecoder().decode(Envelope.self, from: buffer)
            buffer.removeAll(keepingCapacity: buffer.count < 64 * 1024)
            start = end + 1
            guard frame.version == 1, frame.seq == sequence, sequence < UInt64.max else {
                throw Failure.invalidStream
            }
            switch (sequence, frame.event, frame.snapshot) {
            case (0, .snapshot, let snapshot?):
                try validate(snapshot)
                initial = snapshot
            case (1, .ready, nil):
                guard let initial else { throw Failure.invalidStream }
                emit(activity?.supplement(initial) ?? initial)
                self.initial = nil
            case (2..., .update, let snapshot?):
                try validate(snapshot)
                emit(activity?.supplement(snapshot) ?? snapshot)
            case (2..., .heartbeat, nil):
                emit(nil)
            default:
                throw Failure.invalidStream
            }
            sequence += 1
        }
    }

    private func validate(_ snapshot: WatchSnapshot) throws {
        guard snapshot.version == 1, snapshot.mode == mode else { throw Failure.invalidStream }
        var remaining = providers
        for report in snapshot.reports {
            guard let agent = Agent(rawValue: report.provider) else { continue }
            guard remaining.remove(agent) != nil,
                  report.sessions.count <= 512,
                  report.sessions.allSatisfy({
                      !$0.id.isEmpty && $0.id.utf8.count <= 256 && ($0.cwd?.utf8.count ?? 0) <= 4096
                  })
            else { throw Failure.invalidStream }
        }
        guard remaining.isEmpty else { throw Failure.invalidStream }
    }
}
