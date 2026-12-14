#if DEBUG
import OhmaiCore

/// Aggregate diagnostics only. No comparison result can grant or refresh a lease.
public struct Comparison: Sendable, Equatable {
    public let agent: Agent
    public let complete: Bool
    public private(set) var matched = 0
    public private(set) var swiftOnly = 0
    public private(set) var observerOnly = 0
    public private(set) var different = 0
    public private(set) var unknown = 0
    public private(set) var openTurns = 0

    init(agent: Agent, report: WatchSnapshot.Report, swift: [SessionKey: Activity]) {
        self.agent = agent
        complete = report.coverage == "complete"
        guard complete else { return }
        var unmatched = swift.filter { $0.key.agent == agent }
        for row in report.sessions {
            // Swift tracks Codex by conversation, not by its possibly shared writer.
            let codex = agent == .codex
            guard codex || (row.pid ?? 0) > 0 else {
                unknown += 1
                continue
            }
            let key = SessionKey(agent: agent, sessionId: row.id, pid: codex ? 0 : row.pid ?? 0)
            let existing = unmatched.removeValue(forKey: key)
            if row.liveness == "exited" || (!codex && row.liveness != "alive") {
                unknown += 1
                continue
            }
            if codex {
                // A turn is evidence, never a claim that a process is working.
                switch row.turn {
                case "open":
                    openTurns += 1
                    if existing == nil { observerOnly += 1 }
                case "completed", "interrupted":
                    if existing != nil { different += 1 }
                default: unknown += 1
                }
                continue
            }
            let activity: Activity
            switch row.activity {
            case "working": activity = .busy
            case "waiting": activity = .waiting
            case "idle": activity = .idle
            default:
                unknown += 1
                continue
            }
            if existing == nil { observerOnly += 1 }
            else if existing == activity { matched += 1 }
            else { different += 1 }
        }
        swiftOnly = unmatched.count
    }
}
#endif
