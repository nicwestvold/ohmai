import OhmaiCore
import SwiftUI

struct MenuContent: View {
    let model: AppModel
    @Environment(\.dismiss) private var dismiss

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            header
                .padding(.horizontal, 16)
                .padding(.top, 14)
                .padding(.bottom, 12)

            if !model.registry.rowsByKey.isEmpty {
                running
                    .padding(.horizontal, 10)
                    .padding(.bottom, 10)
            }

            Divider().padding(.horizontal, 16)

            UsageSection(usage: model.usage)
                .padding(.horizontal, 16)
                .padding(.vertical, 14)

            if !problems.isEmpty {
                VStack(alignment: .leading, spacing: 6) {
                    ForEach(problems, id: \.self) { problem in
                        Label(problem, systemImage: "exclamationmark.triangle.fill")
                            .font(.callout)
                            .foregroundStyle(Theme.waiting)
                    }
                }
                .padding(.horizontal, 16)
                .padding(.bottom, 12)
            }

            Divider().padding(.horizontal, 16)

            footer
                .padding(6)
        }
        .frame(width: 340)
        .onAppear {
            model.lidRegistration.refresh()
            Task { await model.usage.refresh() }
        }
    }

    // MARK: - Header

    private var header: some View {
        HStack(alignment: .center, spacing: 12) {
            // The app icon's look: amber face on an ink tile.
            HeaderFaceView(face: model.headerFace)
                .foregroundStyle(Theme.amber)
                .frame(width: 44, height: 44)
                .background(Theme.ink, in: RoundedRectangle(cornerRadius: 11, style: .continuous))
                .overlay(RoundedRectangle(cornerRadius: 11, style: .continuous).strokeBorder(.white.opacity(0.08)))
            VStack(alignment: .leading, spacing: 3) {
                Text(title)
                    .font(.title3.weight(.semibold))
                Text(subtitle)
                    .font(.callout)
                    .foregroundStyle(.secondary)
            }
            Spacer(minLength: 0)
        }
    }

    /// What your agents are doing, in words.
    private var title: String {
        let rows = model.registry.rowsByKey.values
        let waiting = rows.count(where: \.needsUser)
        let busy = rows.count { $0.isCurrent && $0.observed == .working }
        switch (busy, waiting) {
        case (0, 0): return "All quiet"
        case (_, 0): return busy == 1 ? "1 agent working" : "\(busy) agents working"
        case (0, _): return waiting == 1 ? "1 agent needs you" : "\(waiting) agents need you"
        default: return "\(busy) working · \(waiting) need\(waiting == 1 ? "s" : "") you"
        }
    }

    /// Which agents are active. Power behavior stays out of the headline; it lives in
    /// Settings → Advanced.
    private var subtitle: String {
        let agents = Agent.allCases.filter { agent in
            model.registry.rowsByKey.values.contains { $0.key.agent == agent && !$0.hasEnded }
        }
        return agents.isEmpty ? "No agents running" : agents.map(\.displayName).joined(separator: " · ")
    }

    // MARK: - Running

    /// A menu, not a list: the rest are summarized.
    private static let maxRows = 10

    private var running: some View {
        let rows = model.registry.rows
        // Minute resolution: second-by-second counting is noise in a menu.
        return TimelineView(.everyMinute) { context in
            VStack(alignment: .leading, spacing: 2) {
                ForEach(rows.prefix(Self.maxRows), id: \.key) { row in
                    SessionRowView(row: row, now: context.date)
                }
                if rows.count > Self.maxRows {
                    Text("and \(rows.count - Self.maxRows) more")
                        .font(.caption)
                        .foregroundStyle(.secondary)
                        .padding(.horizontal, 24)
                        .padding(.top, 2)
                }
            }
        }
    }

    private var problems: [String] {
        var result: [String] = []
        if model.prefsStore.prefs.lidClosedModeEnabled, model.lidRegistration.status == .requiresApproval {
            result.append("Lid-closed mode needs your approval in Login Items")
        }
        if let error = model.lidSession.lastError, model.prefsStore.prefs.lidClosedModeEnabled,
           model.lidRegistration.status == .enabled {
            result.append(error.description)
        }
        if let error = model.assertionError {
            result.append("Couldn't hold the power assertion (IOReturn \(error.code))")
        }
        return result
    }

    // MARK: - Footer

    private var footer: some View {
        VStack(spacing: 0) {
            Button {
                dismiss()  // close the dropdown, like a native menu does
                SettingsWindow.shared.show(model: model)
            } label: {
                MenuRowLabel(title: "Settings…", systemImage: "gearshape", shortcut: "⌘,")
            }
            .keyboardShortcut(",")
            Button { NSApp.terminate(nil) } label: {
                MenuRowLabel(title: "Quit ohmai", systemImage: "power", shortcut: "⌘Q")
            }
            .keyboardShortcut("q")
        }
        .buttonStyle(MenuRowButtonStyle())
    }
}

/// One session: the project first (that's what you recognize), the agent beneath it.
private struct SessionRowView: View {
    let row: SessionRow
    let now: Date

    var body: some View {
        HStack(alignment: .center, spacing: 10) {
            Circle()
                .fill(row.key.agent.color)
                .frame(width: 8, height: 8)
            VStack(alignment: .leading, spacing: 1) {
                Text(project)
                    .fontWeight(.medium)
                    .lineLimit(1)
                    .truncationMode(.middle)
                Text(row.key.agent.displayName)
                    .font(.caption)
                    .foregroundStyle(.secondary)
            }
            Spacer(minLength: 8)
            status
        }
        .opacity(isBackground ? 0.55 : 1)
        .padding(.horizontal, 6)
        .padding(.vertical, 5)
        .background {
            if row.needsUser {
                RoundedRectangle(cornerRadius: 8, style: .continuous).fill(Theme.waiting.opacity(0.12))
            }
        }
        .help(help)
    }

    /// Finished, ended and unconfirmed sessions sit back: nothing to do there.
    private var isBackground: Bool {
        !row.isCurrent || row.observed == .idle
    }

    private var project: String {
        row.project.map { URL(fileURLWithPath: $0).lastPathComponent } ?? "Unknown project"
    }

    @ViewBuilder
    private var status: some View {
        if row.needsUser {
            Label("needs you · \(Self.compact(now.timeIntervalSince(row.since)))", systemImage: "hourglass")
                .font(.callout.weight(.medium))
                .foregroundStyle(Theme.waiting)
                .monospacedDigit()
        } else {
            Text(label)
                .font(.callout)
                .foregroundStyle(.secondary)
                .monospacedDigit()
        }
    }

    private var label: String {
        let elapsed = Self.compact(now.timeIntervalSince(row.since))
        switch row.condition {
        case .ended(let reason):
            let ago = Self.compact(now.timeIntervalSince(row.conditionSince))
            return reason == .exited ? "exited · \(ago)" : "ended · \(ago)"
        case .unconfirmed:
            return "unconfirmed"
        case .current:
            switch row.observed {
            case .working: return "working · \(elapsed)"
            case .waiting: return "needs you · \(elapsed)"
            case .quiet: return "quiet · \(elapsed)"
            case .idle: return "done · \(elapsed)"
            }
        }
    }

    private var help: String {
        let state = switch row.condition {
        case .current:
            row.observed == .quiet ? "Busy, but no sign of work for a while" : ""
        case .unconfirmed:
            "Can't check this session right now. Last seen \(Self.describe(row.observed))."
        case .ended:
            "Was \(Self.describe(row.observed)) when it ended."
        }
        return ([state] + Self.earlier(row.history)).filter { !$0.isEmpty }.joined(separator: "\n")
    }

    /// "Earlier:" then the latest few states, newest first: "Needs you 40m, until 3:10 PM".
    static func earlier(_ history: [SessionRow.Transition], limit: Int = 4) -> [String] {
        guard !history.isEmpty else { return [] }
        return ["Earlier:"] + history.suffix(limit).reversed().map { t in
            let minutes = Int(t.until.timeIntervalSince(t.since) / 60)
            let span = minutes < 1 ? "under a minute" : compact(t.until.timeIntervalSince(t.since))
            let name = describe(t.observed)
            let until = t.until.formatted(date: .omitted, time: .shortened)
            return "\(name.prefix(1).uppercased() + name.dropFirst()) \(span), until \(until)"
        }
    }

    private static func describe(_ observed: SessionRow.Observed) -> String {
        switch observed {
        case .working: "working"
        case .waiting: "waiting for you"
        case .idle: "done"
        case .quiet: "quiet"
        }
    }

    /// "now", "9m", "1h 5m".
    static func compact(_ interval: TimeInterval) -> String {
        let minutes = max(0, Int(interval / 60))
        if minutes < 1 { return "now" }
        if minutes < 60 { return "\(minutes)m" }
        let h = minutes / 60, m = minutes % 60
        return m == 0 ? "\(h)h" : "\(h)h \(m)m"
    }
}
