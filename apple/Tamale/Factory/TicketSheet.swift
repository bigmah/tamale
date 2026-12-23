// A ticket open over the board: what it asks for, the dev's review with its artifact, what
// was sent back and asked, and what can be done with it where it is, the verdict included.
// And the form a ticket is written or changed in.

import SwiftUI
import TamaleKit

struct TicketSheet: View {
    var board: BoardController
    var id: String
    @Environment(\.dismiss) private var dismiss
    @State private var question = ""
    @State private var feedback = ""
    @State private var refusing = false
    @State private var going = false
    @State private var viewing: ArtifactSource?
    /// Whether the ticket's text is open, once it's been opened or closed.
    @State private var ticketOpen: Bool?
    @FocusState private var feedbackFocused: Bool

    var body: some View {
        NavigationStack {
            Group {
                if let factory = board.factory, let ticket = factory.ticket(id) {
                    content(ticket, factory)
                } else {
                    ContentUnavailableView("Gone from the board", systemImage: "questionmark.circle",
                                           description: Text("It may have been moved to the trash."))
                }
            }
            .background(Theme.background)
            .navigationTitle(id)
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button("Close") { dismiss() }
                }
                if let factory = board.factory, let ticket = factory.ticket(id) {
                    ToolbarItem(placement: .primaryAction) { menu(ticket, factory) }
                }
            }
        }
        .fullScreenCover(item: $viewing) { source in
            ArtifactViewer(source: source, revise: { _ in })
        }
    }

    // MARK: - Content

    private func content(_ ticket: Ticket, _ factory: Factory) -> some View {
        let dev = factory.dev(ticket.dev)
        return ScrollView {
            VStack(alignment: .leading, spacing: 16) {
                heading(ticket, dev)
                actions(ticket, factory)
                if let warning = TicketWarning.of(ticket, dev: dev) {
                    Label(warning, systemImage: "exclamationmark.triangle")
                        .font(.footnote)
                        .foregroundStyle(Theme.warning)
                }
                // Open while there's no review to read instead.
                DisclosureGroup(isExpanded: Binding(get: { ticketOpen ?? (ticket.review == nil) },
                                                    set: { ticketOpen = $0 })) {
                    TicketText(ticket: ticket).padding(.top, 8)
                } label: {
                    Text("The ticket").font(.subheadline.weight(.semibold)).foregroundStyle(Theme.bright)
                }
                .tint(Theme.dim)
                if let review = ticket.review {
                    reviewView(review, ticket: ticket, dev: dev)
                } else {
                    VStack(alignment: .leading, spacing: 6) {
                        Text(noReview(ticket.status))
                            .font(.footnote)
                            .foregroundStyle(Theme.dim)
                        if !ticket.note.isEmpty {
                            Text(ticket.note).font(.footnote).foregroundStyle(Theme.foreground)
                        }
                    }
                    .padding(12)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .background(Theme.surface, in: RoundedRectangle(cornerRadius: 8))
                }
            }
            .padding(16)
        }
        .scrollDismissesKeyboard(.interactively)
        .safeAreaInset(edge: .bottom, spacing: 0) {
            VStack(spacing: 0) {
                if ticket.review != nil { askBar(ticket) }
                if ticket.status == "review" { verdictBar(ticket) }
            }
        }
    }

    private func heading(_ ticket: Ticket, _ dev: FactoryDev?) -> some View {
        VStack(alignment: .leading, spacing: 6) {
            HStack(spacing: 6) {
                Badge(text: Ticket.label(ticket.status), color: ticketColor(ticket.status))
                if ticket.round > 1 {
                    Text("round \(ticket.round)").font(.caption).foregroundStyle(Theme.faint)
                }
                if !ticket.effort.isEmpty { Chip(text: ticket.effort) }
                if !ticket.project.isEmpty { Chip(text: ticket.project) }
            }
            Text(ticket.title.isEmpty ? "Untitled" : ticket.title)
                .font(.title3.weight(.semibold))
                .foregroundStyle(Theme.bright)
                .textSelection(.enabled)
            if ticket.skipReview {
                Label(ticket.status == "done" ? "Shipped without review" : "Ships without review",
                      systemImage: "forward.fill")
                    .font(.caption.weight(.medium))
                    .foregroundStyle(Theme.warning)
                    .accessibilityIdentifier("ticket-skip-review")
            }
            if let dev {
                Text("\(dev.name.isEmpty ? dev.id : dev.name) · \(dev.place)")
                    .font(.caption.monospaced())
                    .foregroundStyle(Theme.dim)
                    .lineLimit(1)
                    .truncationMode(.head)
            }
        }
    }

    private func noReview(_ status: String) -> String {
        switch status {
        case "working": "Its dev is on it. The review shows here when it's put up."
        case "failed": "It failed before a review was put up."
        case "backlog", "ready": "Not started yet. Start sends it to its dev."
        default: "No review was put up for this one."
        }
    }

    // MARK: - What can be done with it

    @ViewBuilder
    private func actions(_ ticket: Ticket, _ factory: Factory) -> some View {
        let id = ticket.id
        let starting = board.busy(.start(ticket: id))
        switch ticket.status {
        case "backlog":
            HStack {
                Button { board.run(.move(ticket: id, status: "ready")) } label: {
                    Label("Pick up", systemImage: "arrow.right")
                }
                .buttonStyle(.borderedProminent)
                Spacer()
            }
        case "ready", "failed":
            VStack(alignment: .leading, spacing: 8) {
                HStack {
                    assignMenu(ticket, factory)
                    Spacer()
                    Button { board.run(.start(ticket: id)) } label: {
                        Label(starting ? "Starting…" : ticket.status == "failed" ? "Start again" : "Start",
                              systemImage: ticket.status == "failed" ? "arrow.clockwise" : "play.fill")
                    }
                    .buttonStyle(.borderedProminent)
                    .disabled(ticket.noOne || starting)
                    .accessibilityIdentifier("ticket-start")
                }
                Text(ticket.startHint.hint).font(.caption).foregroundStyle(Theme.faint)
            }
        case "working", "shipping":
            HStack {
                Spacer()
                Button(role: .destructive) { board.run(.takeBack(ticket: id), say: true) } label: {
                    Label("Take back", systemImage: "arrow.uturn.backward")
                }
                .buttonStyle(.bordered)
                .tint(Theme.error)
            }
            Text("Take back stops its dev and makes the ticket ready again.")
                .font(.caption)
                .foregroundStyle(Theme.faint)
        default:
            EmptyView()
        }
    }

    /// Who gets it: a dev on the board, none (Start finds one), or a new one.
    private func assignMenu(_ ticket: Ticket, _ factory: Factory) -> some View {
        let current = factory.dev(ticket.dev)
        return Menu {
            Button(ticket.dev.isEmpty ? "✓ \(ticket.startHint.nobody)" : ticket.startHint.nobody) {
                if !ticket.dev.isEmpty { board.run(.assign(ticket: ticket.id, dev: "")) }
            }
            ForEach(factory.devs) { dev in
                Button(dev.id == ticket.dev ? "✓ \(dev.name) (\(dev.id))" : "\(dev.name) (\(dev.id))") {
                    if dev.id != ticket.dev { board.run(.assign(ticket: ticket.id, dev: dev.id)) }
                }
            }
            Divider()
            Button("Start a new dev…", systemImage: "plus") { board.sheet = .devs(forTicket: ticket.id) }
        } label: {
            Label(current.map { "\($0.name) (\($0.id))" } ?? ticket.startHint.nobody, systemImage: "person")
                .lineLimit(1)
        }
        .buttonStyle(.bordered)
        .accessibilityLabel("Assign to a dev")
    }

    private func menu(_ ticket: Ticket, _ factory: Factory) -> some View {
        Menu {
            if ticket.editable {
                Button("Edit", systemImage: "pencil") { board.sheet = .editor(TicketDraft(ticket)) }
            }
            if ticket.byHand {
                Menu("Move to…", systemImage: "arrow.right.arrow.left") {
                    ForEach([("backlog", "Backlog"), ("ready", "In progress"), ("done", "Done")], id: \.0) { status, label in
                        if status != ticket.status {
                            Button(label) { board.run(.move(ticket: ticket.id, status: status)) }
                        }
                    }
                }
            }
            if ticket.status == "ready" || ticket.status == "failed" {
                Button("Start a new dev…", systemImage: "person.badge.plus") { board.sheet = .devs(forTicket: ticket.id) }
            }
            if ticket.byHand {
                Divider()
                Button("Move to trash", systemImage: "trash", role: .destructive) {
                    board.run(.delete(ticket: ticket.id), say: true)
                    dismiss()
                }
            }
        } label: {
            Image(systemName: "ellipsis.circle")
        }
        .accessibilityLabel("Ticket actions")
    }

    // MARK: - The review

    private func reviewView(_ review: Review, ticket: Ticket, dev: FactoryDev?) -> some View {
        let (markdown, artifacts) = review.prose
        return VStack(alignment: .leading, spacing: 14) {
            HStack(spacing: 8) {
                Text(ticket.status == "review" ? "Up for review" : "The dev's review")
                    .font(.subheadline.weight(.semibold))
                    .foregroundStyle(Theme.bright)
                if !review.branch.isEmpty {
                    Text(review.branch)
                        .font(.caption.monospaced())
                        .foregroundStyle(Theme.dim)
                        .lineLimit(1)
                        .truncationMode(.middle)
                }
            }
            MarkdownView(markdown) { n in
                if n < artifacts.count {
                    ArtifactCard(block: artifacts[n], model: board.model, open: { viewing = $0 })
                }
            }
            .foregroundStyle(Theme.foreground)
            .textSelection(.enabled)
            if !review.feedback.isEmpty {
                VStack(alignment: .leading, spacing: 6) {
                    Text("Sent back so far").font(.subheadline.weight(.semibold)).foregroundStyle(Theme.bright)
                    ForEach(Array(review.feedback.enumerated()), id: \.offset) { i, text in
                        HStack(alignment: .firstTextBaseline, spacing: 8) {
                            Text("\(i + 1)").font(.caption.monospacedDigit()).foregroundStyle(Theme.faint)
                            Text(text).font(.footnote).foregroundStyle(Theme.foreground)
                        }
                    }
                }
            }
            if !review.asked.isEmpty {
                VStack(alignment: .leading, spacing: 10) {
                    Text("Asked of the dev").font(.subheadline.weight(.semibold)).foregroundStyle(Theme.bright)
                    ForEach(Array(review.asked.enumerated()), id: \.offset) { _, asked in
                        VStack(alignment: .leading, spacing: 6) {
                            Text(asked.question)
                                .font(.footnote.weight(.medium))
                                .foregroundStyle(Theme.bright)
                            switch (asked.answer, asked.error) {
                            case (nil, _):
                                HStack(spacing: 6) {
                                    ProgressView().controlSize(.mini)
                                    Text("The dev is answering…")
                                }
                                .font(.footnote)
                                .foregroundStyle(Theme.dim)
                            case (let text?, true):
                                Text(text).font(.footnote).foregroundStyle(Theme.error)
                            case (_?, false):
                                let (markdown, artifacts) = asked.prose
                                MarkdownView(markdown) { n in
                                    if n < artifacts.count {
                                        ArtifactCard(block: artifacts[n], model: board.model, open: { viewing = $0 })
                                    }
                                }
                                    .font(.footnote)
                                    .foregroundStyle(Theme.foreground)
                                    .textSelection(.enabled)
                            }
                        }
                        .padding(10)
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .background(Theme.surface, in: RoundedRectangle(cornerRadius: 8))
                    }
                }
            }
            if let dev, !dev.here {
                Text("The change is on \(dev.host.isEmpty ? "another machine" : dev.host), where its dev runs: open the dev's session to read the code.")
                    .font(.caption)
                    .foregroundStyle(Theme.faint)
            }
        }
    }

    private func askBar(_ ticket: Ticket) -> some View {
        HStack(spacing: 8) {
            TextField("Ask the dev about this…", text: $question, axis: .vertical)
                .lineLimit(1...4)
                .textFieldStyle(.roundedBorder)
                .submitLabel(.send)
                .onSubmit { ask(ticket) }
            Button { ask(ticket) } label: {
                Label("Ask", systemImage: "bubble.left")
            }
            .buttonStyle(.bordered)
            .disabled(question.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
        }
        .padding(.horizontal, 14)
        .padding(.vertical, 8)
        .background(Theme.surface)
    }

    private func ask(_ ticket: Ticket) {
        let text = question.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !text.isEmpty else { return }
        board.run(.ask(ticket: ticket.id, question: text))
        question = ""
    }

    /// Go, asked once more before it ships; no go, with feedback first.
    private func verdictBar(_ ticket: Ticket) -> some View {
        VStack(alignment: .leading, spacing: 8) {
            if going {
                HStack {
                    Text("Ship it by the ticket's ship plan?").font(.footnote.weight(.medium))
                    Spacer()
                    Button("Not yet") { going = false }.buttonStyle(.bordered)
                    Button { verdict(ticket, go: true, feedback: "") } label: {
                        Label("Yes, ship it", systemImage: "checkmark")
                    }
                    .buttonStyle(.borderedProminent)
                    .tint(Theme.added)
                    .accessibilityIdentifier("verdict-go-sure")
                }
            } else if refusing {
                TextField("What should change? A fresh worker gets this.", text: $feedback, axis: .vertical)
                    .lineLimit(2...6)
                    .textFieldStyle(.roundedBorder)
                    .focused($feedbackFocused)
                HStack {
                    Spacer()
                    Button("Cancel") { refusing = false }.buttonStyle(.bordered)
                    Button("Send it back") {
                        verdict(ticket, go: false, feedback: feedback.trimmingCharacters(in: .whitespacesAndNewlines))
                    }
                    .buttonStyle(.borderedProminent)
                    .tint(Theme.error)
                    .disabled(feedback.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
                }
            } else {
                HStack(spacing: 8) {
                    Text("Your call.").font(.footnote).foregroundStyle(Theme.dim)
                    Spacer()
                    Button {
                        refusing = true
                        feedbackFocused = true
                    } label: {
                        Label("No go…", systemImage: "xmark")
                    }
                    .buttonStyle(.bordered)
                    .tint(Theme.error)
                    .accessibilityIdentifier("verdict-nogo")
                    Button { going = true } label: {
                        Label("Go", systemImage: "checkmark")
                    }
                    .buttonStyle(.borderedProminent)
                    .tint(Theme.added)
                    .accessibilityIdentifier("verdict-go")
                }
            }
        }
        .padding(14)
        .background(Theme.surface2)
        .overlay(alignment: .top) { Rectangle().fill(Theme.warning.opacity(0.5)).frame(height: 1) }
        .animation(.snappy, value: going)
        .animation(.snappy, value: refusing)
    }

    private func verdict(_ ticket: Ticket, go: Bool, feedback: String) {
        board.run(.verdict(ticket: ticket.id, go: go, feedback: feedback), say: true)
        dismiss()
    }
}

/// What a ticket asks for, as it was written.
struct TicketText: View {
    var ticket: Ticket

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            let facts = [("Project", ticket.project), ("Repositories", ticket.repos.joined(separator: ", ")),
                         ("Effort", ticket.effort)].filter { !$0.1.isEmpty }
            if !facts.isEmpty {
                VStack(alignment: .leading, spacing: 4) {
                    ForEach(facts, id: \.0) { name, value in
                        HStack(alignment: .firstTextBaseline) {
                            Text(name).font(.caption).foregroundStyle(Theme.faint).frame(width: 92, alignment: .leading)
                            Text(value).font(.footnote).foregroundStyle(Theme.foreground).textSelection(.enabled)
                        }
                    }
                }
            }
            ForEach([("Description", ticket.description), ("Acceptance", ticket.acceptance),
                     ("Ship plan", ticket.shipPlan)], id: \.0) { name, text in
                VStack(alignment: .leading, spacing: 4) {
                    Text(name).font(.caption.weight(.semibold)).foregroundStyle(Theme.dim)
                    if text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
                        Text("Not written.").font(.footnote).italic().foregroundStyle(Theme.faint)
                    } else {
                        MarkdownView(text) { _ in EmptyView() }
                            .font(.footnote)
                            .foregroundStyle(Theme.foreground)
                            .textSelection(.enabled)
                    }
                }
            }
        }
    }
}

// MARK: - Writing a ticket

struct TicketEditor: View {
    var board: BoardController
    @State var draft: TicketDraft
    @Environment(\.dismiss) private var dismiss
    @State private var needsTitle = false

    var body: some View {
        NavigationStack {
            Form {
                Section("Title") {
                    TextField("The outcome, in a line", text: $draft.title, axis: .vertical)
                        .accessibilityIdentifier("ticket-title")
                }
                Section {
                    TextField("Project", text: $draft.project, prompt: Text("api"))
                    Picker("Effort", selection: $draft.effort) {
                        Text("–").tag("")
                        ForEach(efforts, id: \.self) { Text($0).tag($0) }
                    }
                    .pickerStyle(.segmented)
                    if draft.isNew {
                        Picker("Goes to", selection: $draft.status) {
                            Text("Backlog").tag("backlog")
                            Text("In progress").tag("ready")
                        }
                        .pickerStyle(.segmented)
                    }
                } footer: {
                    Text(draft.isNew ? "Effort, then where it goes: the backlog, or picked up." : "Effort: S, M or L.")
                }
                Section {
                    TextField("~/dev/api", text: $draft.repos, axis: .vertical)
                        .font(.body.monospaced())
                        .textInputAutocapitalization(.never)
                        .autocorrectionDisabled()
                } header: {
                    Text("Repositories")
                } footer: {
                    Text("One to a line, or with commas between. Its dev works in the first.")
                }
                Section("Description") {
                    TextField("What to build and why. The dev gets this and nothing else, so say what it needs to know: the context, the constraints, what's out of scope.",
                              text: $draft.description, axis: .vertical)
                        .lineLimit(4...)
                }
                Section("Acceptance") {
                    TextField("What has to be true for it to be done, each a thing that can be checked.",
                              text: $draft.acceptance, axis: .vertical)
                        .lineLimit(3...)
                }
                Section("Ship plan") {
                    TextField("What a go does: merge into main and push; run ./deploy.sh and check the site; open a pull request… Left empty, a go merges the work into the repository's branch and stops there.",
                              text: $draft.shipPlan, axis: .vertical)
                        .lineLimit(3...)
                }
                Section {
                    Toggle("Needs your review", isOn: Binding(get: { !draft.skipReview },
                                                              set: { draft.skipReview = !$0 }))
                        .accessibilityIdentifier("ticket-needs-review")
                } footer: {
                    if draft.skipReview {
                        Text("Ships as soon as its dev is done, without waiting for your go. The dev still writes its review, to read afterwards.")
                    }
                }
                if !draft.isNew {
                    Section {
                        Button("Move to trash", systemImage: "trash", role: .destructive) {
                            board.run(.delete(ticket: draft.id), say: true)
                            dismiss()
                        }
                    } footer: {
                        Text("Take it off the board. The trash keeps it for 30 days, to put back.")
                    }
                }
            }
            .scrollContentBackground(.hidden)
            .background(Theme.background)
            .navigationTitle(draft.isNew ? "New ticket" : draft.id)
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button("Cancel") { dismiss() }
                }
                ToolbarItem(placement: .confirmationAction) {
                    Button(draft.isNew ? "Add ticket" : "Save") { save() }
                        .accessibilityIdentifier("ticket-save")
                }
            }
            .alert("A ticket needs a title.", isPresented: $needsTitle) {
                Button("OK", role: .cancel) {}
            }
        }
    }

    private var efforts: [String] {
        let sizes = ["S", "M", "L"]
        return draft.effort.isEmpty || sizes.contains(draft.effort) ? sizes : sizes + [draft.effort]
    }

    private func save() {
        guard !draft.title.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else {
            needsTitle = true
            return
        }
        board.run(.save(draft))
        dismiss()
    }
}
