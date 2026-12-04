// swift-tools-version:5.3

import PackageDescription

let package = Package(
  name: "tauri-plugin-accountwatch",
  platforms: [
    .iOS(.v13)
  ],
  products: [
    .library(
      name: "tauri-plugin-accountwatch",
      type: .static,
      targets: ["tauri-plugin-accountwatch"])
  ],
  dependencies: [
    .package(name: "Tauri", path: "../.tauri/tauri-api")
  ],
  targets: [
    .target(
      name: "tauri-plugin-accountwatch",
      dependencies: [
        .byName(name: "Tauri")
      ],
      path: "Sources")
  ]
)
