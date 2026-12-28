// swift-tools-version: 6.0
import PackageDescription

let package = Package(
    name: "errand-mac",
    platforms: [.macOS(.v14)],
    targets: [
        .executableTarget(name: "errand-mac", path: "Sources/ErrandMac")
    ]
)
