import SwiftUI
import AppKit

let API = ProcessInfo.processInfo.environment["ERRAND_API_URL"] ?? "http://127.0.0.1:7700"

struct ChatMessage: Identifiable {
    let id = UUID()
    let role: String
    let text: String
    let thoughts: [String]
}

@main
struct ErrandApp: App {
    init() {
        // Bare `swift run` executables launch without an app bundle, so macOS
        // leaves keyboard focus in whatever launched them. Claim it.
        NSApplication.shared.setActivationPolicy(.regular)
        NSApplication.shared.activate()
    }

    var body: some Scene {
        WindowGroup {
            ChatView()
        }
        .defaultSize(width: 420, height: 640)
    }
}

struct BubbleView: View {
    let msg: ChatMessage
    var isUser: Bool { msg.role == "user" }

    var body: some View {
        Text(msg.text)
            .padding(.horizontal, 12)
            .padding(.vertical, 8)
            .background(isUser ? Color.accentColor : Color(nsColor: .controlBackgroundColor))
            .foregroundStyle(isUser ? Color.white : .primary)
            .clipShape(RoundedRectangle(cornerRadius: 16))
            .frame(maxWidth: 300, alignment: isUser ? .trailing : .leading)
            .frame(maxWidth: .infinity, alignment: isUser ? .trailing : .leading)
            .contextMenu {
                ForEach(msg.thoughts, id: \.self) { thought in
                    Text(thought)
                }
            }
    }
}

struct TypingIndicator: View {
    @State private var phase = 0
    private let timer = Timer.publish(every: 0.35, on: .main, in: .common).autoconnect()

    var body: some View {
        HStack(spacing: 5) {
            ForEach(0..<3, id: \.self) { i in
                Circle()
                    .fill(Color.secondary)
                    .frame(width: 6, height: 6)
                    .opacity(phase == i ? 1 : 0.35)
            }
        }
        .padding(.horizontal, 12)
        .padding(.vertical, 10)
        .background(Color(nsColor: .controlBackgroundColor))
        .clipShape(RoundedRectangle(cornerRadius: 16))
        .frame(maxWidth: .infinity, alignment: .leading)
        .onReceive(timer) { _ in phase = (phase + 1) % 3 }
    }
}

struct ChatView: View {
    @State private var messages: [ChatMessage] = []
    @State private var draft = ""
    @State private var typing = false

    var body: some View {
        VStack(spacing: 0) {
            ScrollViewReader { proxy in
                ScrollView {
                    LazyVStack(spacing: 6) {
                        ForEach(messages) { msg in BubbleView(msg: msg).id(msg.id) }
                        if typing {
                            TypingIndicator().id("typing")
                        }
                    }
                    .padding()
                }
                .onChange(of: messages.count) {
                    withAnimation {
                        proxy.scrollTo(messages.last?.id ?? UUID(), anchor: .bottom)
                    }
                }
            }
            Divider()
            HStack(spacing: 8) {
                TextField("ask or send an errand…", text: $draft)
                    .textFieldStyle(.plain)
                    .onSubmit { send() }
                Button("Send") { send() }
                    .disabled(draft.trimmingCharacters(in: .whitespaces).isEmpty || typing)
            }
            .padding(12)
        }
        .task { await load() }
    }

    func send() {
        let text = draft.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !text.isEmpty, !typing else { return }
        draft = ""
        messages.append(ChatMessage(role: "user", text: text, thoughts: []))
        typing = true
        Task {
            let reply = await post(text)
            messages.append(reply)
            typing = false
        }
    }

    func load() async {
        guard let url = URL(string: "\(API)/messages"),
              let (data, _) = try? await URLSession.shared.data(from: url),
              let raw = try? JSONSerialization.jsonObject(with: data) as? [[String: Any]]
        else { return }
        messages = flatten(raw)
    }

    // Converse-format blocks → bubbles. Reasoning and tool calls stay hidden:
    // each thought is parked on the NEXT assistant text bubble, inspectable
    // via right-click. toolResult blocks never render.
    func flatten(_ raw: [[String: Any]]) -> [ChatMessage] {
        var out: [ChatMessage] = []
        var pending: [String] = []
        for msg in raw {
            let role = msg["role"] as? String ?? "assistant"
            for block in msg["content"] as? [[String: Any]] ?? [] {
                if let rc = block["reasoningContent"] as? [String: Any] {
                    let rt = rc["reasoningText"] as? [String: Any]
                    pending.append(rt?["text"] as? String ?? "(reasoning redacted)")
                } else if let tu = block["toolUse"] as? [String: Any],
                          let input = tu["input"] as? [String: Any],
                          let cmd = input["command"] as? String {
                    pending.append("$ \(cmd)")
                } else if let text = block["text"] as? String {
                    out.append(ChatMessage(role: role, text: text,
                                           thoughts: role == "assistant" ? pending : []))
                    pending = []
                }
            }
        }
        return out
    }

    func post(_ text: String) async -> ChatMessage {
        guard let url = URL(string: "\(API)/chat") else {
            return ChatMessage(role: "assistant", text: "(bad url)", thoughts: [])
        }
        var req = URLRequest(url: url)
        req.httpMethod = "POST"
        req.setValue("application/json", forHTTPHeaderField: "Content-Type")
        req.httpBody = try? JSONSerialization.data(withJSONObject: ["message": text])
        do {
            let (data, _) = try await URLSession.shared.data(for: req)
            let json = try JSONSerialization.jsonObject(with: data) as? [String: Any]
            return ChatMessage(
                role: "assistant",
                text: json?["reply"] as? String ?? json?["error"] as? String ?? "(no reply)",
                thoughts: json?["thoughts"] as? [String] ?? []
            )
        } catch {
            return ChatMessage(role: "assistant", text: "(server unreachable)", thoughts: [])
        }
    }
}
