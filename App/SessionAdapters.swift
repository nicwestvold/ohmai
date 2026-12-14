import Foundation
import OhmaiAdapterSupport
import OhmaiCodexAdapter
import OhmaiCore

/// Create Swift watchers only for providers that need independent observation.
/// Dropping a watcher cancels its timer, process sources and directory streams.
@MainActor
protocol SessionAdapter: AnyObject {
    var onEvents: (([ActivityEvent]) -> Void)? { get set }
    var quietLimit: TimeInterval { get set }
    func start()
    func rescan()
}

extension StatusDirectoryAdapter: SessionAdapter {}
extension CodexRolloutAdapter: SessionAdapter {}

extension AppModel {
    static func makeAdapter(_ provider: Agent) -> any SessionAdapter {
        switch provider {
        case .claude: makeClaudeAdapter()
        case .codex: makeCodexAdapter()
        case .pi: makePiAdapter()
        }
    }
}
