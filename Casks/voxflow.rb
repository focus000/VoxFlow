cask "voxflow" do
  version "0.1.1"
  sha256 "60a0b64ec91b9bfd6d430f17219b811aaf7c64f1ac9277b2d34cd7607f0fbde6"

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

  uninstall quit:    "com.voxflow.inputmethod.macos",
            pkgutil: "com.voxflow.inputmethod.macos.pkg",
            delete:  "/Library/Input Methods/VoxFlow.app"

  caveats <<~EOS
    VoxFlow is registered in your macOS Input Sources menu during installation.
    Select VoxFlow from the menu bar Input Sources icon, then hold Fn in any text field to speak.
  EOS
end
