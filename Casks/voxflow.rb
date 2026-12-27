cask "voxflow" do
  version "0.1.2"
  sha256 "ff964fb791559208bb1f5f1c96cff062026fbc87279c5a95ac9c7a2cca705289"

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
            ]

  caveats <<~EOS
    VoxFlow is installed in Launchpad (/Applications/VoxFlow.app) and registered in your macOS Input Sources menu.
    Click "Allow Microphone & On-Device Speech" in the Welcome window, then hold Fn in any text field to speak.
  EOS
end
