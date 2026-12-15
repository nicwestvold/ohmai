import OhmaiCore
import SwiftUI

struct MenuContent: View {
    let model: AppModel
    @Environment(\.dismiss) private var dismiss
    /// Whether the folded settled sessions are listed. Starts folded each launch.
    @State private var showsSettled = false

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
        // Settled sessions fold into one row once there are several, so they don't push
        // the rest of the menu down.
        let split = SettledSummary.split(model.registry.rows)
        let rows = split.shown
        // Minute resolution: second-by-second counting is noise in a menu.
        return TimelineView(.everyMinute) { context in
            VStack(alignment: .leading, spacing: 2) {
                ForEach(rows.prefix(Self.maxRows), id: \.key) { row in
                    SessionRowView(row: row, now: context.date, onSelect: focusAction(for: row))
                }
                if rows.count > Self.maxRows {
                    Text("and \(rows.count - Self.maxRows) more")
                        .font(.caption)
                        .foregroundStyle(.secondary)
                        .padding(.horizontal, 24)
                        .padding(.top, 2)
                }
                if let summary = split.summary {
                    SettledSummaryRow(summary: summary, expanded: showsSettled) { showsSettled.toggle() }
                    if showsSettled {
                        ScrollView {
                            VStack(alignment: .leading, spacing: 0) {
                                ForEach(summary.rows, id: \.key) { row in
                                    SettledLineView(row: row, now: context.date, onSelect: focusAction(for: row))
                                }
                            }
                        }
                        // About eight lines, then it scrolls.
                        .frame(height: min(CGFloat(summary.rows.count) * SettledLineView.height, 8 * SettledLineView.height))
                    }
                }
            }
        }
    }

    /// Clicking a Claude or pi row brings its terminal app forward and closes the menu.
    private func focusAction(for row: SessionRow) -> (() -> Void)? {
        if case .ended = row.condition { return nil }
        // A background session has no terminal to bring forward.
        guard !row.background, TerminalFocus.canFocus(row.key) else { return nil }
        let key = row.key
        return {
            Task { @MainActor in
                if await TerminalFocus.focus(key) { dismiss() } else { NSSound.beep() }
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
    /// Set when the row can bring its terminal forward.
    let onSelect: (() -> Void)?
    @State private var hovering = false

    var body: some View {
        if let onSelect {
            Button(action: onSelect) { content }
                .buttonStyle(.plain)
                .onHover { hovering = $0 }
        } else {
            content
        }
    }

    private var content: some View {
        HStack(alignment: .center, spacing: 10) {
            VStack(alignment: .leading, spacing: 1) {
                // The dot belongs to the project's line, not the row's middle.
                HStack(spacing: 10) {
                    dot
                    Text(project)
                        .fontWeight(.medium)
                        .lineLimit(1)
                        .truncationMode(.middle)
                }
                Text(row.background ? "\(row.key.agent.displayName) · background" : row.key.agent.displayName)
                    .font(.caption)
                    .foregroundStyle(.secondary)
                    .padding(.leading, 18)
            }
            Spacer(minLength: 8)
            status
        }
        .padding(.horizontal, 6)
        .padding(.vertical, 5)
        .background {
            if row.needsUser {
                RoundedRectangle(cornerRadius: 8, style: .continuous).fill(Theme.waiting.opacity(0.12))
            }
            if hovering {
                RoundedRectangle(cornerRadius: 8, style: .continuous).fill(.primary.opacity(0.08))
            }
        }
        .contentShape(Rectangle())
        .help(help)
    }

    /// The agent's color, solid while the session is active and a ring once there's
    /// nothing going on: finished, ended or unconfirmed. Shape, not opacity, so the text
    /// stays readable and the agent's color stays recognizable.
    @ViewBuilder
    private var dot: some View {
        SessionDot(color: row.key.agent.color, settled: row.isSettled)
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

    private var label: String { Self.label(for: row, now: now) }

    static func label(for row: SessionRow, now: Date) -> String {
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
        switch row.condition {
        case .current:
            row.observed == .quiet ? "Busy, but no sign of work for a while" : ""
        case .unconfirmed:
            "Can't check this session right now. Last seen \(Self.describe(row.observed))."
        case .ended:
            "Was \(Self.describe(row.observed)) when it ended."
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
        if h >= 24 { return "\(h / 24)d" }
        return m == 0 ? "\(h)h" : "\(h)h \(m)m"
    }
}

/// A session's dot: the agent's color, solid while active, a ring once settled.
private struct SessionDot: View {
    let color: Color
    let settled: Bool

    var body: some View {
        if settled {
            Circle().strokeBorder(color, lineWidth: 1.5).frame(width: 8, height: 8)
        } else {
            Circle().fill(color).frame(width: 8, height: 8)
        }
    }
}

/// The settled sessions, folded: "11 done" over "grafana ×6, dotfiles, triage, +3".
private struct SettledSummaryRow: View {
    let summary: SettledSummary
    let expanded: Bool
    let toggle: () -> Void
    @State private var hovering = false

    var body: some View {
        Button(action: toggle) {
            HStack(alignment: .center, spacing: 10) {
                VStack(alignment: .leading, spacing: 1) {
                    HStack(spacing: 10) {
                        SessionDot(color: summary.agent?.color ?? .secondary, settled: true)
                        Text(summary.title).fontWeight(.medium)
                    }
                    Text(summary.projects)
                        .font(.caption)
                        .foregroundStyle(.secondary)
                        .lineLimit(1)
                        .truncationMode(.tail)
                        .padding(.leading, 18)
                }
                Spacer(minLength: 8)
                Image(systemName: expanded ? "chevron.up" : "chevron.down")
                    .font(.caption.weight(.semibold))
                    .foregroundStyle(.secondary)
            }
            .padding(.horizontal, 6)
            .padding(.vertical, 5)
            .background {
                if hovering {
                    RoundedRectangle(cornerRadius: 8, style: .continuous).fill(.primary.opacity(0.08))
                }
            }
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .onHover { hovering = $0 }
        .accessibilityLabel("\(summary.title): \(summary.projects)")
        .accessibilityHint(expanded ? "Hides these sessions" : "Lists these sessions")
    }
}

/// One settled session in the unfolded list: a single line.
private struct SettledLineView: View {
    static let height: CGFloat = 22
    let row: SessionRow
    let now: Date
    let onSelect: (() -> Void)?
    @State private var hovering = false

    var body: some View {
        if let onSelect {
            Button(action: onSelect) { content }
                .buttonStyle(.plain)
                .onHover { hovering = $0 }
        } else {
            content
        }
    }

    private var content: some View {
        HStack(spacing: 10) {
            SessionDot(color: row.key.agent.color, settled: true)
            Text(project)
                .font(.callout)
                .lineLimit(1)
                .truncationMode(.middle)
            Spacer(minLength: 8)
            Text(SessionRowView.label(for: row, now: now))
                .font(.caption)
                .foregroundStyle(.secondary)
                .monospacedDigit()
        }
        .padding(.horizontal, 6)
        .frame(height: Self.height)
        .background {
            if hovering {
                RoundedRectangle(cornerRadius: 6, style: .continuous).fill(.primary.opacity(0.08))
            }
        }
        .contentShape(Rectangle())
    }

    private var project: String {
        row.project.map { URL(fileURLWithPath: $0).lastPathComponent } ?? "Unknown project"
    }
}
