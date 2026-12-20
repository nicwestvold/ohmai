import Foundation
import OhmaiAdapterSupport

/// Finds when a Claude session's transcript was last written, from file modification times
/// only. Never opens a transcript: they contain the user's code and prompts.
///
/// Layout: `~/.claude/projects/<folder>/<sessionId>.jsonl`, with subagents in
/// `<folder>/<sessionId>/subagents/*.jsonl`. Workflow agents write one level deeper, in
/// `subagents/workflows/<runId>/*.jsonl`, and a running workflow can leave the main
/// transcript untouched for longer than the quiet limit.
public final class ClaudeTranscriptActivity: TranscriptActivity, @unchecked Sendable {
    private let projects: URL
    /// Remembered transcript location per session, so a scan doesn't list every project.
    private let lock = NSLock()
    private var found: [String: URL] = [:]

    public static var defaultProjectsDirectory: URL {
        FileManager.default.homeDirectoryForCurrentUser.appending(path: ".claude/projects", directoryHint: .isDirectory)
    }

    public init(projects: URL = ClaudeTranscriptActivity.defaultProjectsDirectory) {
        self.projects = projects
    }

    public func lastWrite(for record: StatusRecord) -> Date? {
        lastWrite(sessionId: record.sessionId)
    }

    public func lastWrite(sessionId: String) -> Date? {
        // Session ids are UUIDs; refuse anything that could walk the filesystem.
        guard !sessionId.isEmpty, !sessionId.contains("/"), !sessionId.contains("..") else { return nil }
        guard let transcript = locate(sessionId) else { return nil }
        var newest = modified(transcript)
        let subagents = transcript.deletingPathExtension().appending(path: "subagents", directoryHint: .isDirectory)
        newest = [newest, newestTranscript(in: subagents)].compactMap { $0 }.max()
        for run in directories(in: subagents.appending(path: "workflows", directoryHint: .isDirectory)) {
            newest = [newest, newestTranscript(in: run)].compactMap { $0 }.max()
        }
        return newest
    }

    private func locate(_ sessionId: String) -> URL? {
        let fm = FileManager.default
        lock.lock(); defer { lock.unlock() }
        if let cached = found[sessionId], fm.fileExists(atPath: cached.path) { return cached }
        found[sessionId] = nil
        let folders = (try? fm.contentsOfDirectory(at: projects, includingPropertiesForKeys: nil, options: [.skipsHiddenFiles])) ?? []
        for folder in folders {
            let candidate = folder.appending(path: "\(sessionId).jsonl")
            if fm.fileExists(atPath: candidate.path) {
                if found.count >= 512 { found.removeAll(keepingCapacity: true) }
                found[sessionId] = candidate
                return candidate
            }
        }
        return nil
    }

    private func newestTranscript(in directory: URL) -> Date? {
        let entries = (try? FileManager.default.contentsOfDirectory(
            at: directory, includingPropertiesForKeys: [.contentModificationDateKey], options: [.skipsHiddenFiles])) ?? []
        return entries.filter { $0.pathExtension == "jsonl" }.compactMap(modified).max()
    }

    private func directories(in directory: URL) -> [URL] {
        let entries = (try? FileManager.default.contentsOfDirectory(
            at: directory, includingPropertiesForKeys: [.isDirectoryKey], options: [.skipsHiddenFiles])) ?? []
        return entries.filter { (try? $0.resourceValues(forKeys: [.isDirectoryKey]).isDirectory) == true }
    }

    private func modified(_ url: URL) -> Date? {
        try? url.resourceValues(forKeys: [.contentModificationDateKey]).contentModificationDate
    }
}
