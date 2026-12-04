// A dev's own session (docs/factory.md#devs): its ticket and where it is with it, under the
// top bar, and when its work is up for review, the verdict card above the composer: Go (asked
// once more) or No go with feedback, sent as the dev's page sends it (`{"t":"verdict"}`).

import SwiftUI
import TamaleKit

/// The dev's ticket and phase.
struct DevTicketBar: View {
    var dev: Dev
    var open: () -> Void

    var body: some View {
        HStack(spacing: 8) {
            Image(systemName: "hammer").foregroundStyle(Theme.violet)
            Text(dev.name.isEmpty ? "Its own work" : dev.name)
                .font(.footnote.weight(.medium))
                .foregroundStyle(Theme.bright)
                .lineLimit(1)
            Spacer(minLength: 4)
            if dev.round > 1 {
                Text("round \(dev.round)").font(.caption2).foregroundStyle(Theme.faint)
            }
            Badge(text: phaseLabel, color: phaseColor)
            if !dev.review.isEmpty {
                Button("Review", systemImage: "doc.text.magnifyingglass", action: open)
                    .labelStyle(.iconOnly)
                    .font(.footnote)
            }
        }
        .padding(.horizontal, 14)
        .padding(.vertical, 7)
        .background(Theme.surface)
        .accessibilityElement(children: .combine)
        .accessibilityIdentifier("dev-ticket")
    }

    private var phaseLabel: String {
        dev.phase == "review" ? "your verdict" : dev.phase
    }

    private var phaseColor: Color {
        switch dev.phase {
        case "review": Theme.warning
        case "working", "shipping": Theme.accent
        case "shipped": Theme.added
        case "failed": Theme.error
        default: Theme.faint
        }
    }

    /// Whether there's a ticket to show.
    static func shows(_ dev: Dev?) -> Bool {
        guard let dev else { return false }
        return !(dev.ticket.isEmpty && dev.title.isEmpty) && !dev.phase.isEmpty && dev.phase != "idle"
    }
}

/// The verdict on what the dev put up for review.
struct VerdictCard: View {
    var dev: Dev
    var verdict: (_ go: Bool, _ feedback: String) -> Void
    var open: () -> Void
    @State private var going = false
    @State private var refusing = false
    @State private var feedback = ""
    @FocusState private var feedbackFocused: Bool

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            HStack(spacing: 6) {
                Image(systemName: "checkmark.seal.fill").foregroundStyle(Theme.warning)
                Text("Up for review").font(.subheadline.weight(.semibold))
                if dev.round > 1 {
                    Text("round \(dev.round)").font(.caption).foregroundStyle(Theme.faint)
                }
            }
            if !dev.name.isEmpty {
                Text(dev.name).font(.footnote.weight(.medium)).foregroundStyle(Theme.bright)
            }
            if !dev.headline.isEmpty {
                Text(dev.headline).font(.footnote).foregroundStyle(Theme.foreground)
            }
            if going {
                HStack {
                    Text("Ship it by the ticket's ship plan?").font(.footnote.weight(.medium))
                    Spacer()
                    Button("Not yet") { going = false }.buttonStyle(.bordered)
                    Button {
                        verdict(true, "")
                        going = false
                    } label: {
                        Label("Yes, ship it", systemImage: "checkmark")
                    }
                    .buttonStyle(.borderedProminent)
                    .tint(Theme.added)
                    .accessibilityIdentifier("dev-go-sure")
                }
            } else if refusing {
                TextField("What should change? A fresh worker gets this.", text: $feedback, axis: .vertical)
                    .lineLimit(1...5)
                    .textFieldStyle(.roundedBorder)
                    .focused($feedbackFocused)
                HStack {
                    Button("Cancel") { refusing = false }.buttonStyle(.bordered)
                    Spacer()
                    Button("Send it back") {
                        verdict(false, feedback.trimmingCharacters(in: .whitespacesAndNewlines))
                        refusing = false
                        feedback = ""
                    }
                    .buttonStyle(.borderedProminent)
                    .tint(Theme.error)
                    .disabled(feedback.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
                }
            } else {
                HStack(spacing: 8) {
                    Button { going = true } label: {
                        Label("Go", systemImage: "checkmark").frame(maxWidth: .infinity)
                    }
                    .buttonStyle(.borderedProminent)
                    .tint(Theme.added)
                    .accessibilityIdentifier("dev-go")
                    Button {
                        refusing = true
                        feedbackFocused = true
                    } label: {
                        Label("No go…", systemImage: "xmark").frame(maxWidth: .infinity)
                    }
                    .buttonStyle(.bordered)
                    .tint(Theme.error)
                    if !dev.review.isEmpty {
                        Button("Review", action: open).buttonStyle(.bordered)
                    }
                }
            }
        }
        .padding(14)
        .background(Theme.surface2)
        .overlay(alignment: .top) { Rectangle().fill(Theme.warning.opacity(0.5)).frame(height: 1) }
        .animation(.snappy, value: going)
        .animation(.snappy, value: refusing)
    }
}

/// The review the dev wrote, to read before the verdict.
struct DevReviewSheet: View {
    var dev: Dev
    @Environment(\.dismiss) private var dismiss

    /// The review with its artifact blocks (```openui) left out: the conversation draws
    /// them, as the dev put the review up there too.
    static func withoutArtifacts(_ markdown: String) -> String {
        var out: [Substring] = []
        var inArtifact = false
        for line in markdown.split(separator: "\n", omittingEmptySubsequences: false) {
            let t = line.trimmingCharacters(in: .whitespaces)
            if !inArtifact && t.hasPrefix("```openui") {
                inArtifact = true
                out.append("*The review's artifact is in the conversation.*")
            } else if inArtifact {
                if t == "```" { inArtifact = false }
            } else {
                out.append(line)
            }
        }
        return out.joined(separator: "\n")
    }

    var body: some View {
        NavigationStack {
            ScrollView {
                VStack(alignment: .leading, spacing: 12) {
                    if !dev.branch.isEmpty {
                        Text(dev.branch).font(.caption.monospaced()).foregroundStyle(Theme.dim)
                    }
                    MarkdownView(Self.withoutArtifacts(dev.review)) { _ in EmptyView() }
                        .foregroundStyle(Theme.foreground)
                        .textSelection(.enabled)
                }
                .padding(16)
                .frame(maxWidth: .infinity, alignment: .leading)
            }
            .background(Theme.background)
            .navigationTitle(dev.ticket.isEmpty ? "Review" : dev.ticket)
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .confirmationAction) {
                    Button("Done") { dismiss() }
                }
            }
        }
    }
}
