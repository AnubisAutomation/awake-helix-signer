// swift-tools-version:5.3

import PackageDescription

let package = Package(
  name: "tauri-plugin-keyvault",
  platforms: [
    .iOS(.v13)
  ],
  products: [
    .library(
      name: "tauri-plugin-keyvault",
      type: .static,
      targets: ["tauri-plugin-keyvault"])
  ],
  dependencies: [
    .package(name: "Tauri", path: "../.tauri/tauri-api")
  ],
  targets: [
    .target(
      name: "tauri-plugin-keyvault",
      dependencies: [
        .byName(name: "Tauri")
      ],
      path: "Sources")
  ]
)
