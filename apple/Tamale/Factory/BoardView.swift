// A factory's board (docs/factory.md), as the web page's (web/src/ui/factory.rs) but for a
// phone: the tickets in sections by where they are, the devs under them, and the sheets over
// them where a ticket is read and given its verdict, written, the devs are taken on and the
// trash is emptied. Everything it asks goes to the factory as a `factory_op`, and the board
// comes back changed in its next `factory` message.

import SwiftUI
import TamaleKit

/// What's open over the board.
enum BoardSheet: Identifiable, Equatable {
    /// A ticket to read, act on, and give its verdict, by id.
    case ticket(String)
    /// A ticket being written or changed.
    case editor(TicketDraft)
    /// The devs, opened for a ticket (whose repository a new dev is offered) or for none.
    case devs(forTicket: String?)
    case trash

    var id: String {
        switch self {
        case .ticket(let id): "ticket \(id)"
        case .editor(let draft): "editor \(draft.id)"
        case .devs(let id): "devs \(id ?? "")"
        case .trash: "trash"
        }
    }
}

/// The board's state over the session: what's open, and how what it asked went.
@MainActor
@Observable
final class BoardController {
    let model: SessionModel
    var sheet: BoardSheet?
    /// Why something asked couldn't be done, for an alert.
    var error: String?
    /// What was done, shown for a moment.
    var toast: String?

    init(model: SessionModel) {
        self.model = model
    }

    var factory: Factory? { model.factory }

    /// Asks the factory for `op`, and says how it went: what went wrong always, what was done
    /// when `say` (as the web board does).
    func run(_ op: FactoryOp, say: Bool = false) {
        Task {
            switch await model.factoryOp(op) {
            case .success(let message):
                if say, !message.isEmpty { toast = message }
            case .failure(let failure):
                error = failure.localizedDescription
            }
        }
    }

    func busy(_ op: FactoryOp) -> Bool { model.factoryBusy(op.what) }
}

extension View {
    /// The board's alert for what went wrong and its note on what was done. `active` is
    /// false where a sheet over this view would show them instead.
    func boardFeedback(_ board: BoardController, active: Bool = true) -> some View {
        modifier(BoardFeedback(board: board, active: active))
    }
}

struct BoardFeedback: ViewModifier {
    var board: BoardController
    var active: Bool

    func body(content: Content) -> some View {
        content
            .alert("The factory couldn't do that",
                   isPresented: Binding(get: { active && board.error != nil }, set: { if !$0 { board.error = nil } })) {
                Button("OK", role: .cancel) { board.error = nil }
            } message: {
                Text(board.error ?? "")
            }
            .overlay(alignment: .bottom) {
                if active, let toast = board.toast {
                    Text(toast)
                        .font(.footnote)
                        .foregroundStyle(Theme.bright)
                        .padding(.horizontal, 14)
                        .padding(.vertical, 9)
                        .background(Theme.surface3, in: Capsule())
                        .overlay(Capsule().stroke(Theme.border))
                        .padding(.bottom, 16)
                        .padding(.horizontal, 20)
                        .transition(.move(edge: .bottom).combined(with: .opacity))
                        .task(id: toast) {
                            try? await Task.sleep(for: .seconds(4))
                            if board.toast == toast { board.toast = nil }
                        }
                        .onTapGesture { board.toast = nil }
                }
            }
            .animation(.snappy, value: board.toast)
    }
}

/// The colour a ticket's status is drawn in.
func ticketColor(_ status: String) -> Color {
    switch status {
    case "review": Theme.warning
    case "working", "shipping": Theme.accent
    case "failed": Theme.error
    case "done": Theme.added
    case "ready": Theme.violet
    default: Theme.faint
    }
}

/// The colour of a dev's dot.
func devColor(_ state: String) -> Color {
    switch state {
    case "working": Theme.accent
    case "approval", "signin": Theme.warning
    case "offline": Theme.faint.opacity(0.6)
    default: Theme.added
    }
}

struct BoardView: View {
    var model: SessionModel
    @State private var board: BoardController

    init(model: SessionModel) {
        self.model = model
        _board = State(initialValue: BoardController(model: model))
    }

    var body: some View {
        @Bindable var board = board
        Group {
            if let factory = model.factory {
                if factory.tickets.isEmpty {
                    empty(factory)
                } else {
                    list(factory)
                }
            } else {
                VStack(spacing: 10) {
                    ProgressView()
                    Text(model.connection.isLive ? "Waiting for the board…" : "The board shows once connected.")
                        .font(.footnote)
                        .foregroundStyle(Theme.dim)
                }
                .frame(maxWidth: .infinity, maxHeight: .infinity)
            }
        }
        .safeAreaInset(edge: .top, spacing: 0) {
            if let factory = model.factory { header(factory) }
        }
        .background(Theme.background)
        .boardFeedback(board, active: board.sheet == nil)
        .sheet(item: $board.sheet) { sheet in
            Group {
                switch sheet {
                case .ticket(let id): TicketSheet(board: board, id: id)
                case .editor(let draft): TicketEditor(board: board, draft: draft)
                case .devs(let id): DevsSheet(board: board, forTicket: id)
                case .trash: TrashSheet(board: board)
                }
            }
            .boardFeedback(board)
        }
    }

    // MARK: - Parts

    private func header(_ factory: Factory) -> some View {
        let stats: [(String, Int, String)] = [
            ("review", factory.count("review"), "to review"),
            ("failed", factory.count("failed"), "failed"),
            ("working", factory.count("working") + factory.count("shipping"), "in the works"),
        ].filter { $0.1 > 0 }
        return VStack(alignment: .leading, spacing: 8) {
            HStack(spacing: 8) {
                Text("🏭")
                Text("Board").font(.headline)
                if !factory.host.isEmpty {
                    Label(factory.host, systemImage: "desktopcomputer")
                        .font(.caption)
                        .foregroundStyle(Theme.dim)
                        .accessibilityLabel("This factory's machine: \(factory.host)")
                }
                Spacer(minLength: 0)
                Button {
                    board.sheet = .trash
                } label: {
                    Label(factory.trash.isEmpty ? "Trash" : "\(factory.trash.count)", systemImage: "trash")
                        .labelStyle(.titleAndIcon)
                }
                .buttonStyle(.bordered)
                .controlSize(.small)
                .tint(factory.trash.isEmpty ? Theme.dim : Theme.foreground)
                .accessibilityLabel(factory.trash.isEmpty ? "The trash is empty" : "The trash: \(factory.trash.count)")
                Button {
                    board.sheet = .editor(TicketDraft())
                } label: {
                    Label("Ticket", systemImage: "plus")
                }
                .buttonStyle(.borderedProminent)
                .controlSize(.small)
                .accessibilityIdentifier("board-new-ticket")
            }
            if !stats.isEmpty {
                HStack(spacing: 10) {
                    ForEach(stats, id: \.0) { status, n, label in
                        (Text("\(n)").bold() + Text(" \(label)"))
                            .foregroundStyle(ticketColor(status))
                    }
                }
                .font(.caption)
            }
        }
        .padding(.horizontal, 14)
        .padding(.vertical, 8)
        .background(Theme.surface)
    }

    private func empty(_ factory: Factory) -> some View {
        List {
            ContentUnavailableView {
                Label { Text("Nothing on the board yet") } icon: { Text("🏭") }
            } description: {
                Text("Write a ticket, or tell the factory what you want built and it writes them. Then give each to a dev: it has a worker make the change, and puts it up here for your go or no go.")
            } actions: {
                Button("Write a ticket") { board.sheet = .editor(TicketDraft()) }
                    .buttonStyle(.borderedProminent)
                Button("Set up a dev") { board.sheet = .devs(forTicket: nil) }
                    .buttonStyle(.bordered)
            }
            .listRowBackground(Color.clear)
            devsSection(factory)
        }
        .scrollContentBackground(.hidden)
    }

    private func list(_ factory: Factory) -> some View {
        // With one repository there's nothing to tell apart.
        let headed = factory.repos().count > 1
        return List {
            ForEach(BoardColumn.all) { column in
                let tickets = factory.column(column.statuses)
                // Shipping and Failed only show when there's something in them.
                if !tickets.isEmpty || !["shipping", "failed"].contains(column.id) {
                    Section {
                        if tickets.isEmpty {
                            Text(column.empty)
                                .font(.footnote)
                                .foregroundStyle(Theme.faint)
                                .listRowBackground(Theme.surface)
                        }
                        ForEach(factory.byRepo(column.statuses), id: \.repo.id) { repo, tickets in
                            if headed {
                                Label("\(repo.name)  \(tickets.count)", systemImage: "folder")
                                    .font(.caption.weight(.semibold))
                                    .foregroundStyle(Theme.dim)
                                    .listRowBackground(Theme.surface)
                                    .listRowSeparator(.hidden, edges: .bottom)
                                    .accessibilityAddTraits(.isHeader)
                            }
                            ForEach(tickets) { ticket in
                                Button {
                                    board.sheet = .ticket(ticket.id)
                                } label: {
                                    TicketRow(ticket: ticket, factory: factory, board: board)
                                }
                                .buttonStyle(.plain)
                                .listRowBackground(Theme.surface)
                                .contextMenu { TicketActions(board: board, ticket: ticket, factory: factory) }
                            }
                        }
                    } header: {
                        HStack {
                            Text(column.title)
                            Spacer()
                            Text("\(tickets.count)").monospacedDigit()
                        }
                    }
                }
            }
            devsSection(factory)
        }
        .scrollContentBackground(.hidden)
    }

    private func devsSection(_ factory: Factory) -> some View {
        Section {
            if factory.devs.isEmpty {
                Text("None yet: a dev is what works a ticket.")
                    .font(.footnote)
                    .foregroundStyle(Theme.faint)
                    .listRowBackground(Theme.surface)
            }
            ForEach(factory.devs) { dev in
                Button { board.sheet = .devs(forTicket: nil) } label: {
                    HStack(spacing: 10) {
                        Circle().fill(devColor(dev.state)).frame(width: 8, height: 8)
                        Text(dev.name.isEmpty ? dev.id : dev.name).font(.subheadline.weight(.medium))
                        if !dev.here && !dev.host.isEmpty && dev.host != factory.host {
                            Label(dev.host, systemImage: "desktopcomputer")
                                .font(.caption)
                                .foregroundStyle(Theme.dim)
                        }
                        Spacer(minLength: 4)
                        Text(dev.doing)
                            .font(.caption)
                            .foregroundStyle(Theme.dim)
                            .lineLimit(1)
                    }
                    .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .listRowBackground(Theme.surface)
            }
            Button {
                board.sheet = .devs(forTicket: nil)
            } label: {
                Label(factory.available.isEmpty ? "Devs" : "\(factory.available.count) could join",
                      systemImage: "person.2")
                    .font(.subheadline)
                    .foregroundStyle(factory.available.isEmpty ? Theme.accent : Theme.warning)
            }
            .listRowBackground(Theme.surface)
        } header: {
            Text("Devs")
        }
    }
}

/// One ticket in its section: where it is, who has it, and the latest word on it.
struct TicketRow: View {
    var ticket: Ticket
    var factory: Factory
    var board: BoardController

    var body: some View {
        let dev = factory.dev(ticket.dev)
        let status = ticket.status
        let step = dev.flatMap { d in
            (status == "working" || status == "shipping") && d.ticket == ticket.id && !d.step.isEmpty ? d.step : nil
        }
        let note = status == "backlog" || status == "ready" ? "" : ticket.note
        VStack(alignment: .leading, spacing: 5) {
            HStack(spacing: 6) {
                Text(ticket.id)
                    .font(.caption.monospaced().weight(.semibold))
                    .foregroundStyle(Theme.dim)
                if !ticket.effort.isEmpty { Chip(text: ticket.effort) }
                if !ticket.project.isEmpty { Chip(text: ticket.project) }
                if ticket.skipReview { NoReviewChip() }
                Spacer(minLength: 4)
                if ticket.round > 1 {
                    Text("round \(ticket.round)").font(.caption2).foregroundStyle(Theme.faint)
                }
                if !["backlog", "ready", "done"].contains(status) {
                    Badge(text: Ticket.label(status), color: ticketColor(status))
                }
            }
            Text(ticket.title.isEmpty ? "Untitled" : ticket.title)
                .font(.subheadline.weight(.medium))
                .foregroundStyle(Theme.bright)
                .fixedSize(horizontal: false, vertical: true)
            if !note.isEmpty {
                Text(note)
                    .font(.caption)
                    .foregroundStyle(Theme.dim)
                    .lineLimit(3)
            }
            if let step {
                HStack(spacing: 6) {
                    ProgressView().controlSize(.mini)
                    Text(step).lineLimit(1)
                }
                .font(.caption)
                .foregroundStyle(Theme.accent)
            }
            if let warning = TicketWarning.of(ticket, dev: dev) {
                Label(warning, systemImage: "exclamationmark.triangle")
                    .font(.caption)
                    .foregroundStyle(Theme.warning)
            }
            HStack(spacing: 6) {
                if let dev {
                    Circle().fill(devColor(dev.state)).frame(width: 6, height: 6)
                    Text(dev.name.isEmpty ? dev.id : dev.name)
                } else if status == "ready" {
                    Text(ticket.startHint.nobody)
                }
                Spacer(minLength: 0)
                if board.busy(.start(ticket: ticket.id)) {
                    Text("Starting…").foregroundStyle(Theme.accent)
                } else {
                    Text(formatIdle(Date.now.timeIntervalSince1970 - (status == "backlog" ? ticket.created : ticket.updated)))
                }
            }
            .font(.caption)
            .foregroundStyle(Theme.faint)
        }
        .padding(.vertical, 3)
        .contentShape(Rectangle())
        .accessibilityIdentifier("ticket-\(ticket.id)")
    }
}

/// What a ticket's dev needs that only the user can give, as the web card warns.
enum TicketWarning {
    static func of(_ ticket: Ticket, dev: FactoryDev?) -> String? {
        guard let dev else { return nil }
        let status = ticket.status
        if dev.state == "approval" && dev.ticket == ticket.id && status != "review" {
            return "Its dev is waiting on you: an approval or a question, in the dev's session."
        }
        if dev.state == "signin" && dev.ticket == ticket.id && (status == "working" || status == "shipping") {
            return "Its dev's sign-in ran out. Sign in again on its machine (its session offers to), and it goes on from where it stopped."
        }
        if dev.state == "offline" && ["ready", "working", "shipping", "review"].contains(status) {
            return "Its dev can't be reached right now."
        }
        return nil
    }
}

struct Chip: View {
    var text: String

    var body: some View {
        Text(text)
            .font(.caption2.weight(.medium))
            .padding(.horizontal, 6)
            .padding(.vertical, 1)
            .foregroundStyle(Theme.dim)
            .background(Theme.surface3, in: RoundedRectangle(cornerRadius: 4))
    }
}

/// On the card of a ticket that ships without review.
struct NoReviewChip: View {
    var body: some View {
        Label("no review", systemImage: "forward.fill")
            .labelStyle(.titleAndIcon)
            .font(.caption2.weight(.medium))
            .lineLimit(1)
            .padding(.horizontal, 6)
            .padding(.vertical, 1)
            .foregroundStyle(Theme.warning)
            .background(Theme.warning.opacity(0.15), in: Capsule())
            .accessibilityLabel("Ships without review")
    }
}

/// What can be done with a ticket where it is, as the web card's buttons: for its context menu.
struct TicketActions: View {
    var board: BoardController
    var ticket: Ticket
    var factory: Factory

    var body: some View {
        let id = ticket.id
        switch ticket.status {
        case "backlog":
            Button("Pick up", systemImage: "arrow.right") { board.run(.move(ticket: id, status: "ready")) }
        case "ready":
            Button("Start", systemImage: "play.fill") { board.run(.start(ticket: id)) }
                .disabled(ticket.noOne || board.busy(.start(ticket: id)))
        case "review":
            Button("Review", systemImage: "checkmark.seal") { board.sheet = .ticket(id) }
        case "failed":
            Button("Start again", systemImage: "arrow.clockwise") { board.run(.start(ticket: id)) }
                .disabled(ticket.noOne || board.busy(.start(ticket: id)))
            Button("To backlog", systemImage: "tray") { board.run(.move(ticket: id, status: "backlog")) }
        case "working", "shipping":
            Button("Take back", systemImage: "arrow.uturn.backward", role: .destructive) {
                board.run(.takeBack(ticket: id), say: true)
            }
        default:
            EmptyView()
        }
        if ticket.editable {
            Button("Edit", systemImage: "pencil") { board.sheet = .editor(TicketDraft(ticket)) }
        }
        if ticket.byHand {
            Button("Move to trash", systemImage: "trash", role: .destructive) {
                board.run(.delete(ticket: id), say: true)
            }
        }
    }
}
