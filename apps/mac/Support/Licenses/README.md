Licence texts for the native libraries in FnSpeak.app that aren't Rust crates.
`scripts/third-party-notices.py` puts them at the top of the notices file it
writes into the bundle. In each file, the lines before the first blank line
are the heading; the rest is the licence as its authors published it.

Add a file here when the app starts shipping another native library.
