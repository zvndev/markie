import SwiftUI

// The UI tests drive Markie RS by bundle ID. This host is the control: a
// plain SwiftUI text field, to see how the simulator's keyboard behaves.
@main
struct HostApp: App {
    @State private var text = ""
    var body: some Scene {
        WindowGroup {
            VStack {
                Text("Markie spike test host")
                TextField("Control field", text: $text).textFieldStyle(.roundedBorder).frame(width: 400)
            }
        }
    }
}
