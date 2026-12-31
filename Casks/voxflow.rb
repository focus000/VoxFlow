cask "voxflow" do
  version "0.1.14"
  sha256 "c499e1a55eb74dd6057f2d2185cfdee9599659c47329c5d0f5d62303cb757675"

  url "https://github.com/focus000/VoxFlow/releases/download/v#{version}/VoxFlow-v#{version}-macos-universal.pkg"
  name "VoxFlow"
  desc "Local zero-configuration voice input method powered by Apple CoreML ANE"
  homepage "https://github.com/focus000/VoxFlow"

  depends_on macos: ">= :sequoia"

  preflight do
    system_command "/usr/bin/xattr",
                   args: ["-dr", "com.apple.quarantine", staged_path.to_s]
  end

  pkg "VoxFlow-v#{version}-macos-universal.pkg"

  uninstall quit:    [
              "com.voxflow.inputmethod.macos",
              "com.voxflow.launcher.macos",
            ],
            pkgutil: "com.voxflow.inputmethod.macos.pkg",
            delete:  [
              "/Applications/VoxFlow.app",
              "/Library/Input Methods/VoxFlow.app",
              "~/Applications/VoxFlow.app",
              "~/Library/Input Methods/VoxFlow.app",
            ]

  caveats <<~EOS
    VoxFlow is installed in Launchpad (/Applications/VoxFlow.app) and registered in your macOS Input Sources menu.
    Grant Microphone and Accessibility permissions, hold Option+Space (or F5 / Fn Hold), and speak Chinese or English in any text field.
  EOS
end
