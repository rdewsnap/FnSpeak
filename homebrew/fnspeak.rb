# Template for the future rdewsnap/homebrew-fnspeak tap (Casks/fnspeak.rb).
# After each release, set `version` and `sha256` to the dmg's
# sha256 from the release job summary (or the SHA256SUMS release asset).
cask "fnspeak" do
  version "1.0.5"
  sha256 "1838c3471fc7f8738b80ef4538a78964f3b4de3ffb0768c902114fcc68b40f85"

  url "https://github.com/rdewsnap/FnSpeak/releases/download/v#{version}/FnSpeak-#{version}.dmg"
  name "FnSpeak"
  desc "Local-first voice dictation that cleans up what you said"
  homepage "https://github.com/rdewsnap/FnSpeak"

  livecheck do
    url :url
    strategy :github_latest
  end

  depends_on arch: :arm64
  depends_on macos: ">= :sonoma"

  app "FnSpeak.app"

  zap trash: [
    "~/Library/Application Support/FnSpeak",
  ]
end
