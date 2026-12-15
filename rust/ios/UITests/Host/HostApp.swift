import SwiftUI

// The UI tests drive Markie RS by bundle ID. This host is the control: a
// plain SwiftUI text field, to see how the simulator's keyboard behaves, and
// (lane G) a stock text view, to read the edit menu iOS itself shows.
@main
struct HostApp: App {
    @State private var text = ""
    @State private var note = "Reference text for the edit menu. Long press a word here to see the menu iOS shows."
    var body: some Scene {
        WindowGroup {
            VStack {
                Text("Markie spike test host")
                TextField("Control field", text: $text).textFieldStyle(.roundedBorder).frame(width: 400)
                TextEditor(text: $note).font(.title3).frame(width: 600, height: 160).border(.gray)
                    .accessibilityIdentifier("reference-text")
            }
        }
    }
}
