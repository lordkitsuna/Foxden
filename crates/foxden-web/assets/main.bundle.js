// Nothing runs here. The Jellyfin Android app is a WebView around the
// server's web client, written for jellyfin-web: it takes a script whose
// name matches `main.*.bundle.js` as the sign that the web client loaded
// (without one it gives up after 10 s: "Connection cannot be
// established"), and answers that request with its own script, which
// loads the app's native shell and then this file again
// (`?deferred=true`). So every page links this file, a classic script by
// that name (`asset::APP_BRIDGE`). The signed-in user the app also reads
// is kept by navigation.js (`jellyfin_credentials`).
