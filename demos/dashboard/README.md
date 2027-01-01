# Local dashboard preview

On macOS, build this checkout with `cd app && swift build -j 2`. From the repository root run
`python3 demos/dashboard/serve.py --binary app/.build/debug/Guardian`.
Omit the binary argument to use the installed app after running `bash scripts/install-app.sh`.
Open http://127.0.0.1:8765/ and press Ctrl-C in the terminal to stop the server.

The browser requests a SwiftUI render on launch, resize, refresh and navigation. No timer runs while idle.
Click a section, a reading, the disk tile, or a disclosure in System to explore. Below 700 points
the section menu replaces the sidebar. Settings, profile changes, file actions, chart scrubbing and
other native controls are unavailable in this read-only preview.

Each request runs the actual view against local data, which can include private paths and service
details. Keep the server on loopback and never proxy or publish it. The server passes only known
view options to the app and stores temporary renders in a private directory.
