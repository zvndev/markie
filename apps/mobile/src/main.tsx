import { createRoot } from "react-dom/client";
import { App } from "@capacitor/app";
import { Capacitor, CapacitorHttp } from "@capacitor/core";
import "./styles.css";
import { MarkieMobileApp } from "./app";
import { installBundledFonts } from "@/lib/fonts/bundled-fonts";
import { fetchTransport } from "./lib/http";
import { nativeTransport } from "./lib/native-http";
import { platformSecureStore } from "./lib/secure-store";
import { sweepShareFiles } from "./lib/native";
import { installCrashReports } from "./lib/crash-reports";
import { startTextSize } from "./lib/text-size";
import { paintTone, loadThemeMode, resolveTone, systemPrefersDark } from "./lib/theme-mode";

const native = Capacitor.isNativePlatform();
document.documentElement.dataset.platform = Capacitor.getPlatform();
// Crash and error reports, first, so an error while the app starts is caught
// too. Native only, and only through the native HTTP stack (lib/crash-reports.ts).
let appVersion = __MARKIE_MOBILE_VERSION__;
if (native) void App.getInfo().then((info) => { appVersion = info.version; }).catch(() => undefined);
installCrashReports({
  native,
  platform: Capacitor.getPlatform(),
  version: () => appVersion,
  test: typeof __MARKIE_MOBILE_DEV_SERVERS__ !== "undefined" && __MARKIE_MOBILE_DEV_SERVERS__ === true,
  send: (request) => CapacitorHttp.request(request),
});
// A development build made with MARKIE_CRASH_PROBE=1 throws one uncaught
// error after launch, so a report can be proved on a simulator with nobody
// touching it. Every other build compiles this away (vite.config.ts).
if (native && typeof __MARKIE_MOBILE_CRASH_PROBE__ !== "undefined" && __MARKIE_MOBILE_CRASH_PROBE__ === true) {
  setTimeout(() => {
    throw new Error("Crash probe: deliberately verifying crash reports");
  }, 3000);
}
// The same font files the desktop ships, inside the app bundle.
installBundledFonts();
// Paint before the first frame so a launch never flashes the wrong tone.
paintTone(resolveTone(loadThemeMode(), systemPrefersDark()));
// The system's text size, now and whenever the app comes back to the front.
startTextSize(Capacitor.getPlatform());
// A file exported for the share sheet never outlives the launch after it.
void sweepShareFiles();

createRoot(document.getElementById("root")!).render(
  <MarkieMobileApp
    native={native}
    transport={native ? nativeTransport() : fetchTransport()}
    secure={platformSecureStore(native)}
  />
);
