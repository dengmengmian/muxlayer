#!/usr/bin/env ruby
# Generates native/apple/MeshViaApple.xcodeproj reproducibly.
# Requires the `xcodeproj` Ruby gem (installed for local development).
require "xcodeproj"
require "fileutils"

root = File.expand_path("..", __dir__)
apple = File.join(root, "native", "apple")
project_path = File.join(apple, "MeshViaApple.xcodeproj")
FileUtils.rm_rf(project_path)
project = Xcodeproj::Project.new(project_path)
project.root_object.attributes["LastUpgradeCheck"] = "2600"
project.root_object.attributes["LastSwiftUpdateCheck"] = "2600"

shared_group = project.main_group.new_group("Shared")
mac_group = project.main_group.new_group("macOS")
ios_group = project.main_group.new_group("iOS")
ffi_group = project.main_group.new_group("FFI")

shared_files = {
  "control_protocol" => shared_group.new_file("Shared/ControlProtocol.swift"),
  "core" => shared_group.new_file("Shared/MeshViaCore.swift"),
  "tunnel_manager" => shared_group.new_file("Shared/TunnelManager.swift"),
  "provider" => shared_group.new_file("Shared/PacketTunnelProvider.swift"),
  "control_server" => shared_group.new_file("Shared/ControlServer.swift")
}
mac_files = {
  "app" => mac_group.new_file("macos/MeshViaMacHost/AppDelegate.swift"),
  "host_plist" => mac_group.new_file("macos/MeshViaMacHost/Info.plist"),
  "host_entitlements" => mac_group.new_file("macos/MeshViaMacHost/MeshViaMacHost.entitlements"),
  "tunnel_plist" => mac_group.new_file("macos/MeshViaMacTunnel/Info.plist"),
  "tunnel_entitlements" => mac_group.new_file("macos/MeshViaMacTunnel/MeshViaMacTunnel.entitlements")
}
ios_files = {
  "app" => ios_group.new_file("ios/MeshViaIOS/MeshViaIOSApp.swift"),
  "app_plist" => ios_group.new_file("ios/MeshViaIOS/Info.plist"),
  "app_entitlements" => ios_group.new_file("ios/MeshViaIOS/MeshViaIOS.entitlements"),
  "tunnel_plist" => ios_group.new_file("ios/MeshViaIOSTunnel/Info.plist"),
  "tunnel_entitlements" => ios_group.new_file("ios/MeshViaIOSTunnel/MeshViaIOSTunnel.entitlements")
}
ffi_group.new_file("FFI/include/MeshViaTunnel-Bridging-Header.h")
ffi_group.new_file("FFI/include/meshvia_ffi.h")

mac_host = project.new_target(:application, "MeshViaMacHost", :osx, "13.0")
mac_tunnel = project.new_target(:app_extension, "MeshViaMacTunnel", :osx, "13.0")
ios_app = project.new_target(:application, "MeshViaIOS", :ios, "16.0")
ios_tunnel = project.new_target(:app_extension, "MeshViaIOSTunnel", :ios, "16.0")

mac_host.add_file_references([
  shared_files["tunnel_manager"],
  shared_files["control_protocol"],
  shared_files["control_server"],
  mac_files["app"]
])
mac_host.add_system_framework("NetworkExtension")
mac_host.add_system_framework("Security")

mac_tunnel.add_file_references([
  shared_files["core"],
  shared_files["control_protocol"],
  shared_files["provider"]
])
mac_tunnel.add_system_framework("NetworkExtension")
mac_tunnel.add_system_framework("Network")
mac_tunnel.add_system_framework("Security")

ios_app.add_file_references([
  shared_files["tunnel_manager"],
  shared_files["control_protocol"],
  ios_files["app"]
])
ios_app.add_system_framework("NetworkExtension")
ios_app.add_system_framework("Security")

ios_tunnel.add_file_references([
  shared_files["core"],
  shared_files["control_protocol"],
  shared_files["provider"]
])
ios_tunnel.add_system_framework("NetworkExtension")
ios_tunnel.add_system_framework("Network")
ios_tunnel.add_system_framework("Security")

def settings(target, values)
  target.build_configurations.each do |configuration|
    values.each do |key, value|
      configuration.build_settings[key] = value
    end
  end
end

common = {
  "SWIFT_VERSION" => "5.0",
  "GENERATE_INFOPLIST_FILE" => "NO",
  "CLANG_ENABLE_MODULES" => "YES",
  "CODE_SIGN_STYLE" => "Automatic",
  "DEVELOPMENT_TEAM" => "",
  "MARKETING_VERSION" => "0.1.0",
  "CURRENT_PROJECT_VERSION" => "1",
  "ENABLE_HARDENED_RUNTIME" => "YES",
  "ENABLE_USER_SCRIPT_SANDBOXING" => "NO",
  "COPY_PHASE_STRIP" => "NO"
}

settings(mac_host, common.merge(
  "INFOPLIST_FILE" => "macos/MeshViaMacHost/Info.plist",
  "PRODUCT_BUNDLE_IDENTIFIER" => "com.meshvia.app.host",
  "CODE_SIGN_ENTITLEMENTS" => "macos/MeshViaMacHost/MeshViaMacHost.entitlements",
  "MACOSX_DEPLOYMENT_TARGET" => "13.0",
  "LD_RUNPATH_SEARCH_PATHS" => "$(inherited) @executable_path/../Frameworks"
))
settings(mac_tunnel, common.merge(
  "INFOPLIST_FILE" => "macos/MeshViaMacTunnel/Info.plist",
  "PRODUCT_BUNDLE_IDENTIFIER" => "com.meshvia.app.host.tunnel",
  "CODE_SIGN_ENTITLEMENTS" => "macos/MeshViaMacTunnel/MeshViaMacTunnel.entitlements",
  "MACOSX_DEPLOYMENT_TARGET" => "13.0",
  "APPLICATION_EXTENSION_API_ONLY" => "YES",
  "SKIP_INSTALL" => "YES",
  "SWIFT_OBJC_BRIDGING_HEADER" => "$(SRCROOT)/FFI/include/MeshViaTunnel-Bridging-Header.h",
  "HEADER_SEARCH_PATHS" => "$(SRCROOT)/FFI/include",
  "OTHER_LDFLAGS" => "$(inherited) -lmeshvia_ffi",
  "LIBRARY_SEARCH_PATHS" => "$(SRCROOT)/build/macos"
))
settings(ios_app, common.merge(
  "INFOPLIST_FILE" => "ios/MeshViaIOS/Info.plist",
  "PRODUCT_BUNDLE_IDENTIFIER" => "com.meshvia.app.ios",
  "CODE_SIGN_ENTITLEMENTS" => "ios/MeshViaIOS/MeshViaIOS.entitlements",
  "IPHONEOS_DEPLOYMENT_TARGET" => "16.0",
  "TARGETED_DEVICE_FAMILY" => "1,2",
  "LD_RUNPATH_SEARCH_PATHS" => "$(inherited) @executable_path/Frameworks"
))
settings(ios_tunnel, common.merge(
  "INFOPLIST_FILE" => "ios/MeshViaIOSTunnel/Info.plist",
  "PRODUCT_BUNDLE_IDENTIFIER" => "com.meshvia.app.ios.tunnel",
  "CODE_SIGN_ENTITLEMENTS" => "ios/MeshViaIOSTunnel/MeshViaIOSTunnel.entitlements",
  "IPHONEOS_DEPLOYMENT_TARGET" => "16.0",
  "APPLICATION_EXTENSION_API_ONLY" => "YES",
  "SKIP_INSTALL" => "YES",
  "SWIFT_OBJC_BRIDGING_HEADER" => "$(SRCROOT)/FFI/include/MeshViaTunnel-Bridging-Header.h",
  "HEADER_SEARCH_PATHS" => "$(SRCROOT)/FFI/include",
  "OTHER_LDFLAGS" => "$(inherited) -lmeshvia_ffi",
  "LIBRARY_SEARCH_PATHS[sdk=iphoneos*]" => "$(SRCROOT)/build/ios-device",
  "LIBRARY_SEARCH_PATHS[sdk=iphonesimulator*]" => "$(SRCROOT)/build/ios-sim"
))

def embed_extension(app_target, extension_target)
  app_target.add_dependency(extension_target)
  phase = app_target.new_copy_files_build_phase("Embed App Extensions")
  phase.dst_subfolder_spec = "13"
  build_file = phase.add_file_reference(extension_target.product_reference)
  build_file.settings = { "ATTRIBUTES" => ["RemoveHeadersOnCopy"] }
end

embed_extension(mac_host, mac_tunnel)
embed_extension(ios_app, ios_tunnel)

project.build_configurations.each do |configuration|
  configuration.build_settings["SWIFT_VERSION"] = "5.0"
  configuration.build_settings["MACOSX_DEPLOYMENT_TARGET"] = "13.0"
  configuration.build_settings["IPHONEOS_DEPLOYMENT_TARGET"] = "16.0"
end

project.save
puts "generated #{project_path}"
