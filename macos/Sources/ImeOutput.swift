import Foundation

indirect enum ImeOutput: Equatable {
    case none
    case reset
    case preedit(String)
    case candidates([String])
    case commit(String)
    case commitAndCompose(String, ImeOutput)

    init(json: String) {
        guard
            let data = json.data(using: .utf8),
            let obj = try? JSONSerialization.jsonObject(with: data) as? [String: Any],
            let type_ = obj["type"] as? String
        else { self = .none; return }

        switch type_ {
        case "commit":
            self = .commit(obj["text"] as? String ?? "")
        case "preedit":
            self = .preedit(obj["text"] as? String ?? "")
        case "candidates":
            self = .candidates(obj["candidates"] as? [String] ?? [])
        case "commit_and_compose":
            let text = obj["text"] as? String ?? ""
            if let nextObj = obj["next"],
               let nextData = try? JSONSerialization.data(withJSONObject: nextObj),
               let nextJson = String(data: nextData, encoding: .utf8) {
                self = .commitAndCompose(text, ImeOutput(json: nextJson))
            } else {
                self = .commit(text)
            }
        case "reset":
            self = .reset
        default:
            self = .none
        }
    }
}
