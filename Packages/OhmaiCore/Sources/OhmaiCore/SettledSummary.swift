import Foundation

extension SessionRow {
    /// Nothing going on: finished, ended or unconfirmed. The menu shows these with a ring.
    public var isSettled: Bool { !isCurrent || observed == .idle }
}

/// Settled sessions folded into one menu row, so a long day's finished sessions don't
/// push the rest of the menu down.
public struct SettledSummary: Sendable, Equatable {
    /// Fewer settled sessions than this stay as ordinary rows.
    public static let threshold = 3
    /// Projects named before the rest become "+N".
    static let namedProjects = 3

    /// The settled rows, in the registry's order.
    public let rows: [SessionRow]
    /// "11 done", "9 done · 2 ended".
    public let title: String
    /// "grafana ×6, dotfiles, triage, +3": the most frequent projects first, then the most recent.
    public let projects: String
    /// The agent all of them belong to, or nil when they're mixed.
    public let agent: Agent?

    /// Splits rows into the ones shown in full and, when there are enough, a summary of the rest.
    public static func split(_ rows: [SessionRow]) -> (shown: [SessionRow], summary: SettledSummary?) {
        let settled = rows.filter(\.isSettled)
        guard settled.count >= threshold else { return (rows, nil) }
        return (rows.filter { !$0.isSettled }, SettledSummary(settled))
    }

    init(_ rows: [SessionRow]) {
        self.rows = rows
        var done = 0, unconfirmed = 0, ended = 0
        for row in rows {
            switch row.condition {
            case .current: done += 1
            case .unconfirmed: unconfirmed += 1
            case .ended: ended += 1
            }
        }
        title = [(done, "done"), (ended, "ended"), (unconfirmed, "unconfirmed")]
            .filter { $0.0 > 0 }
            .map { "\($0.0) \($0.1)" }
            .joined(separator: " · ")

        var counts: [String: Int] = [:]
        // Rows run oldest first, so a later index is a more recent session.
        var lastSeen: [String: Int] = [:]
        for (index, row) in rows.enumerated() {
            let name = row.project.map { URL(fileURLWithPath: $0).lastPathComponent } ?? "Unknown project"
            counts[name, default: 0] += 1
            lastSeen[name] = index
        }
        let ordered = counts.keys.sorted {
            (counts[$0]!, lastSeen[$0]!) > (counts[$1]!, lastSeen[$1]!)
        }
        var parts = ordered.prefix(Self.namedProjects).map { counts[$0]! > 1 ? "\($0) ×\(counts[$0]!)" : $0 }
        if ordered.count > Self.namedProjects { parts.append("+\(ordered.count - Self.namedProjects)") }
        projects = parts.joined(separator: ", ")

        let agents = Set(rows.map(\.key.agent))
        agent = agents.count == 1 ? agents.first : nil
    }
}
