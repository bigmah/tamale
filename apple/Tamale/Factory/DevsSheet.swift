// The board's devs, by machine (the factory's own first), where a running dev is taken on, a
// new one started in a repository on the factory's machine, or one taken off the board; and the
// trash, where a ticket is put back or deleted for good.

import SwiftUI
import TamaleKit

struct DevsSheet: View {
    var board: BoardController
    /// The ticket they were opened for: a new dev is offered its repository.
    var forTicket: String?
    @Environment(\.dismiss) private var dismiss
    @State private var dir = ""

    var body: some View {
        NavigationStack {
            let factory = board.factory ?? Factory()
            List {
                Section {
                    Text("A dev is a tamale session in a repository. It takes one ticket at a time: a worker makes the change in a worktree, the dev reads it and puts it up for your verdict, and ships it on a go.")
                        .font(.footnote)
                        .foregroundStyle(Theme.dim)
                        .listRowBackground(Color.clear)
                }
                if factory.devs.isEmpty {
                    Section {
                        Text("No devs on the board yet. Starting a ticket that says which repository it's for starts one there.")
                            .font(.footnote)
                            .foregroundStyle(Theme.faint)
                            .listRowBackground(Theme.surface)
                    }
                }
                ForEach(Factory.byMachine(factory.devs, this: factory.host), id: \.host) { machine in
                    Section {
                        ForEach(machine.devs) { dev in
                            DevRow(board: board, dev: dev).listRowBackground(Theme.surface)
                        }
                    } header: {
                        MachineLine(host: machine.host, this: machine.host == factory.host, devs: machine.devs)
                    }
                }
                if !factory.available.isEmpty {
                    ForEach(Factory.byMachine(factory.available, this: factory.host), id: \.host) { machine in
                        Section {
                            ForEach(machine.devs) { found in
                                HStack(spacing: 10) {
                                    Circle().fill(devColor(found.state)).frame(width: 8, height: 8)
                                    VStack(alignment: .leading, spacing: 2) {
                                        Text(found.cwd).font(.subheadline.monospaced())
                                        Text("\(found.state) · \(found.id)").font(.caption).foregroundStyle(Theme.dim)
                                    }
                                    Spacer()
                                    Button("Take on") { board.run(.addDev(session: found.id), say: true) }
                                        .buttonStyle(.borderedProminent)
                                        .controlSize(.small)
                                }
                                .listRowBackground(Theme.surface)
                            }
                        } header: {
                            VStack(alignment: .leading, spacing: 2) {
                                Text("Running, not on the board")
                                MachineLine(host: machine.host, this: machine.host == factory.host, devs: machine.devs)
                            }
                        }
                    }
                }
                Section {
                    if let forTicket {
                        Text("For \(forTicket)").font(.caption).foregroundStyle(Theme.dim)
                    }
                    HStack {
                        TextField("The repository it works in, e.g. ~/dev/api", text: $dir)
                            .font(.body.monospaced())
                            .textInputAutocapitalization(.never)
                            .autocorrectionDisabled()
                            .submitLabel(.go)
                            .onSubmit(start)
                        Button {
                            start()
                        } label: {
                            Label(board.busy(.startDev(dir: "")) ? "Starting…" : "Start dev", systemImage: "play.fill")
                        }
                        .buttonStyle(.borderedProminent)
                        .controlSize(.small)
                        .disabled(board.busy(.startDev(dir: "")) || dir.trimmingCharacters(in: .whitespaces).isEmpty)
                    }
                    .listRowBackground(Theme.surface)
                } header: {
                    Text(factory.host.isEmpty ? "Start one on this machine" : "Start one on \(factory.host)")
                } footer: {
                    VStack(alignment: .leading, spacing: 6) {
                        Text("Or start one yourself: `tamale dev` in the repository, or `/dev` in a session there. The board is its machine's: a dev on another machine is for the factory there.")
                        if let problem = factory.problem {
                            Text("The devs on other machines can't be reached: \(problem)").foregroundStyle(Theme.warning)
                        }
                    }
                }
            }
            .scrollContentBackground(.hidden)
            .background(Theme.background)
            .navigationTitle("Devs")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .confirmationAction) {
                    Button("Done") { dismiss() }
                }
            }
        }
        .onAppear {
            // Opened for a ticket, it's a new dev in its repository that's wanted.
            if let forTicket, let repo = board.factory?.ticket(forTicket)?.firstRepo { dir = repo }
        }
    }

    private func start() {
        let typed = dir.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !typed.isEmpty else { return }
        board.run(.startDev(dir: typed), say: true)
        dir = ""
    }
}

/// A machine's name over its devs: which is the factory's own, and how many can be reached.
struct MachineLine: View {
    var host: String
    var this: Bool
    var devs: [FactoryDev]

    var body: some View {
        let reached = devs.filter { $0.state != "offline" }.count
        let online = this || reached > 0
        HStack(spacing: 6) {
            Circle().fill(online ? Theme.added : Theme.faint.opacity(0.6)).frame(width: 7, height: 7)
            Text(host.isEmpty ? "Another machine" : host)
            if this { Text("the factory's machine").foregroundStyle(Theme.faint) }
            Spacer(minLength: 4)
            Text("\(devs.count) dev\(devs.count == 1 ? "" : "s")\(this ? "" : " · \(reached) reachable")")
                .foregroundStyle(Theme.faint)
        }
        .font(.caption)
        .textCase(nil)
    }
}

struct DevRow: View {
    var board: BoardController
    var dev: FactoryDev
    @State private var removing = false

    var body: some View {
        let starting = board.busy(.restartDev(dev: dev.id))
        HStack(alignment: .top, spacing: 10) {
            Circle().fill(devColor(dev.state)).frame(width: 8, height: 8).padding(.top, 6)
            VStack(alignment: .leading, spacing: 2) {
                HStack(spacing: 6) {
                    Text(dev.name.isEmpty ? dev.id : dev.name).font(.subheadline.weight(.medium))
                    Text(dev.id).font(.caption.monospaced()).foregroundStyle(Theme.faint)
                }
                Text(dev.place)
                    .font(.caption.monospaced())
                    .foregroundStyle(Theme.dim)
                    .lineLimit(1)
                    .truncationMode(.head)
                Text([dev.doing, dev.step, dev.model].filter { !$0.isEmpty }.joined(separator: " · "))
                    .font(.caption)
                    .foregroundStyle(Theme.dim)
                if let problem = dev.problem {
                    Text(problem).font(.caption).foregroundStyle(Theme.warning)
                }
            }
            Spacer(minLength: 4)
            VStack(alignment: .trailing, spacing: 6) {
                // One on this machine that isn't running: the factory starts it again.
                if dev.restart {
                    Button {
                        board.run(.restartDev(dev: dev.id), say: true)
                    } label: {
                        Label(starting ? "Starting…" : "Start", systemImage: "play.fill")
                    }
                    .buttonStyle(.borderedProminent)
                    .controlSize(.small)
                    .disabled(starting)
                }
                Button("Remove", role: .destructive) { removing = true }
                    .buttonStyle(.bordered)
                    .controlSize(.small)
                    .tint(Theme.error)
            }
        }
        .confirmationDialog("Take \(dev.name.isEmpty ? dev.id : dev.name) off the board?", isPresented: $removing,
                            titleVisibility: .visible) {
            Button("Remove", role: .destructive) { board.run(.removeDev(dev: dev.id), say: true) }
        } message: {
            Text("Its session keeps running.")
        }
    }
}

// MARK: - The trash

struct TrashSheet: View {
    var board: BoardController
    @Environment(\.dismiss) private var dismiss
    @State private var emptying = false

    var body: some View {
        NavigationStack {
            let trash = board.factory?.trash ?? []
            List {
                Section {
                    Text(trash.isEmpty
                         ? "Nothing in the trash. A ticket moved here stays 30 days, to put back on the board."
                         : "Tickets taken off the board. Restore puts one back where it was; each is deleted for good 30 days after it came here.")
                        .font(.footnote)
                        .foregroundStyle(Theme.dim)
                        .listRowBackground(Color.clear)
                }
                ForEach(trash) { ticket in
                    VStack(alignment: .leading, spacing: 6) {
                        HStack(spacing: 6) {
                            Text(ticket.id).font(.caption.monospaced().weight(.semibold)).foregroundStyle(Theme.dim)
                            Text(ticket.title).font(.subheadline.weight(.medium)).foregroundStyle(Theme.bright)
                        }
                        Text(line(ticket)).font(.caption).foregroundStyle(Theme.faint)
                        HStack {
                            Spacer()
                            Button("Delete", role: .destructive) { board.run(.purge(ticket: ticket.id), say: true) }
                                .buttonStyle(.bordered)
                                .controlSize(.small)
                                .tint(Theme.error)
                            Button {
                                board.run(.restore(ticket: ticket.id), say: true)
                            } label: {
                                Label("Restore", systemImage: "arrow.uturn.backward")
                            }
                            .buttonStyle(.borderedProminent)
                            .controlSize(.small)
                        }
                    }
                    .padding(.vertical, 2)
                    .listRowBackground(Theme.surface)
                }
                if !trash.isEmpty {
                    Section {
                        Button("Empty trash", systemImage: "trash", role: .destructive) { emptying = true }
                            .listRowBackground(Theme.surface)
                    }
                }
            }
            .scrollContentBackground(.hidden)
            .background(Theme.background)
            .navigationTitle("Trash")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .confirmationAction) {
                    Button("Done") { dismiss() }
                }
            }
            .confirmationDialog("Delete all \(trash.count) for good?", isPresented: $emptying, titleVisibility: .visible) {
                Button("Delete them", role: .destructive) { board.run(.emptyTrash, say: true) }
                Button("Not yet", role: .cancel) {}
            }
        }
    }

    private func line(_ ticket: Ticket) -> String {
        let now = Date.now.timeIntervalSince1970
        let left = Int((30 - (now - ticket.trashed) / 86400).rounded(.up))
        let goes = left <= 1 ? "goes for good within a day" : "goes for good in \(left) days"
        return ["was \(Ticket.label(ticket.status))", ticket.project,
                "trashed \(formatIdle(now - ticket.trashed))", goes]
            .filter { !$0.isEmpty }
            .joined(separator: " · ")
    }
}
