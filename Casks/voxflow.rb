cask "voxflow" do
  version "0.1.12"
  sha256 "634831cf914d99c14696996833af600b3320e2f06e202c72b98419cc03f67aaf"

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
