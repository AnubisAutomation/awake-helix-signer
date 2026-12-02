// swift-tools-version:5.3

import PackageDescription

let package = Package(
  name: "tauri-plugin-walletwatch",
  platforms: [
    .iOS(.v13)
  ],
  products: [
    .library(
      name: "tauri-plugin-walletwatch",
      type: .static,
      targets: ["tauri-plugin-walletwatch"])
  ],
  dependencies: [
    .package(name: "Tauri", path: "../.tauri/tauri-api")
  ],
  targets: [
    .target(
      name: "tauri-plugin-walletwatch",
      dependencies: [
        .byName(name: "Tauri")
      ],
      path: "Sources")
  ]
)
