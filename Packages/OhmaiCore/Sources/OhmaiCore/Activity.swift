import Foundation

/// A supported agent tool.
public enum Agent: String, Sendable, Hashable, CaseIterable, Codable {
    case claude
    case codex
    case pi

    public var displayName: String {
        switch self {
        case .claude: "Claude Code"
        case .codex: "Codex"
        case .pi: "pi"
        }
    }
}

/// Identifies one running agent instance (a **Session**).
public struct SessionKey: Sendable, Hashable {
    public let agent: Agent
    public let sessionId: String
    public let pid: Int32

    public init(agent: Agent, sessionId: String, pid: Int32) {
        self.agent = agent
        self.sessionId = sessionId
        self.pid = pid
    }
}

/// A session's state.
public enum Activity: String, Sendable, Hashable {
    case busy
    /// Waiting on the user (an approval or a question).
    case waiting
    case idle
    case gone
}

/// Why an adapter reported a session `gone`. Leases ignore it: `gone` always releases.
/// The session registry uses it to tell the user what happened.
public enum GoneReason: String, Sendable, Hashable {
    /// The process exited, or its pid now belongs to another process.
    case exited
    /// Still running, but busy with no sign of work past the quiet limit.
    case quiet
    /// The turn finished: the session is waiting for the user's next prompt.
    case finished
    /// A live session's status or turn could not be read or understood.
    case unrecognized
}

/// What every adapter emits.
public struct ActivityEvent: Sendable, Equatable {
    public let session: SessionKey
    public let activity: Activity
    public let at: Date
    /// The session's working directory. Metadata only, shown in the dropdown.
    public let project: String?
    /// When the session entered this activity, per the agent's own records (e.g. Claude's
    /// `statusUpdatedAt`). Lets durations survive an ohmai restart. Nil if unknown.
    public let since: Date?
    /// Only for `gone`, when the adapter knows why.
    public let reason: GoneReason?
    /// Runs with no terminal of its own. Display only: leases ignore it.
    public let background: Bool

    public init(
        session: SessionKey, activity: Activity, at: Date, project: String? = nil, since: Date? = nil,
        reason: GoneReason? = nil, background: Bool = false
    ) {
        self.background = background
        self.session = session
        self.activity = activity
        self.at = at
        self.project = project
        self.since = since
        self.reason = activity == .gone ? reason : nil
    }
}
