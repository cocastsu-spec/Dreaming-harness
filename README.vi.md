# Dreaming Harness

[English](README.md) · [Windows](#windows) · [Linux](#linux) · [Kết nối](#connect) · [Ứng dụng Windows](desktop/README.md)

Dreaming dùng máy chủ Rust và giao diện Rust/WebAssembly để lập kế hoạch cho dự án Git trên máy bạn. Bạn có thể chọn hồ sơ Lead, tạo nhiệm vụ, xem trạng thái và dừng nhiệm vụ. Máy chủ độc lập này **chưa chạy mô hình AI thật**. Chọn mô hình, runtime hay worktree không đồng nghĩa với cấp quyền thực thi.

Đây là dự án không chính thức phát triển từ mã nguồn T3 Code. Dự án không trực thuộc, không được bảo trợ và không do T3 Tools, Inc. bảo trì.

## Lấy mã nguồn

Cài [Git](https://git-scm.com/downloads/) và [Rust stable qua rustup](https://rustup.rs/). Quá trình biên dịch không cần trình quản lý gói JavaScript. Mở terminal tại thư mục riêng của bạn. Các lệnh bên dưới dùng thư mục đầu ra mặc định của Cargo và biên dịch cả máy chủ lẫn giao diện từ cùng một phiên bản. Nếu có lỗi, dừng tại bước đó.

```sh
git clone --depth 1 --branch main https://github.com/cocastsu-spec/Dreaming-harness.git
cd Dreaming-harness
```

## Windows

**Đã có bản Windows?** Giải nén toàn bộ thư mục, giữ tệp DLL đi kèm cạnh **Dreaming.exe** rồi nhấp đúp vào ứng dụng. Máy cần có WebView2. Không cần mở terminal hay nhập mã. Chọn **Project → Open project folder…** để đổi thư mục. Khi mở lại, Dreaming khôi phục dự án vừa dùng. Xem [hướng dẫn desktop](desktop/README.md).

Mở **Developer PowerShell** với [MSVC C++ Build Tools](https://learn.microsoft.com/en-us/windows/dev-environment/rust/setup), Windows SDK và Rust stable bản MSVC. Chạy trên trình duyệt **không cần WSL** và không phải biên dịch Tauri. Đây là hướng dẫn biên dịch từ mã nguồn, chưa phải kết quả kiểm thử trên Windows hay WebView2.

```powershell
$ErrorActionPreference = 'Stop'
rustup target add wasm32-unknown-unknown
if ($LASTEXITCODE) { throw 'rustup failed' }
cargo install --locked --version '=0.2.130' wasm-bindgen-cli
if ($LASTEXITCODE) { throw 'wasm-bindgen-cli install failed' }
cargo build --locked --release --manifest-path .\Cargo.toml -p dreaming-server
if ($LASTEXITCODE) { throw 'Server build failed' }
cargo build --locked --release --manifest-path .\Cargo.toml -p dreaming-web --target wasm32-unknown-unknown
if ($LASTEXITCODE) { throw 'UI build failed' }
wasm-bindgen .\target\wasm32-unknown-unknown\release\dreaming_web.wasm --target web --no-typescript --remove-name-section --out-dir .\ui\dist
if ($LASTEXITCODE) { throw 'WASM binding failed' }
Copy-Item .\ui\index.html,.\ui\boot.js -Destination .\ui\dist\
$Styles = 'app','navigation','conversations','settings' | ForEach-Object {
  Get-Content -LiteralPath ".\ui\$_.css" -Raw -Encoding UTF8
}
[IO.File]::WriteAllText((Join-Path (Resolve-Path .\ui\dist).Path 'app.css'), ($Styles -join ''), [Text.UTF8Encoding]::new($false))
```

**Desktop:** tiếp tục [biên dịch ứng dụng](desktop/README.md#build-from-source) và bỏ qua các bước dành cho trình duyệt.

**Chỉ dành cho trình duyệt:** chạy máy chủ với một dự án mẫu mới trong chính cửa sổ đó, rồi [kết nối](#connect).

```powershell
$Demo = Join-Path $env:LOCALAPPDATA ("Dreaming-demo-" + [guid]::NewGuid())
$Project = Join-Path $Demo 'Sample project'
New-Item -ItemType Directory -Path $Project -Force | Out-Null
git init -q "$Project"
if ($LASTEXITCODE) { throw 'Git init failed' }
git -C "$Project" -c user.name="Local test" -c user.email="test@example.invalid" commit -q --allow-empty -m "Start demo"
if ($LASTEXITCODE) { throw 'Demo commit failed' }
& .\target\release\dreaming-server.exe (Join-Path $Demo 'Private') "$Project" (Resolve-Path .\ui\dist).Path
```

## Linux

Cần trình biên dịch và trình liên kết C để dựng SQLite đi kèm. Chạy từ thư mục gốc của kho mã:

```sh
rustup target add wasm32-unknown-unknown
cargo install --locked --version '=0.2.130' wasm-bindgen-cli
cargo build --locked --release --manifest-path Cargo.toml -p dreaming-server
sh ui/build.sh
```

Khởi động máy chủ với một dự án mẫu mới:

```sh
demo="$(mktemp -d "$HOME/.dreaming-demo.XXXXXXXX")" &&
git init -q "$demo/Sample project" &&
git -C "$demo/Sample project" -c user.name="Local test" -c user.email="test@example.invalid" commit -q --allow-empty -m "Start demo" &&
./target/release/dreaming-server "$demo/Private" "$demo/Sample project" "$PWD/ui/dist"
```

## Connect

1. Giữ riêng cửa sổ terminal của máy chủ. Mở địa chỉ `url` vừa in ra trên trình duyệt **cùng máy**. Địa chỉ dùng `127.0.0.1` và cổng tạm thời. Không mở trực tiếp `ui/dist/index.html`.
2. Trong vòng 10 phút, dán giá trị `token` vào ô **Pairing code** rồi chọn **Connect**. Mã chỉ dùng một lần. Không đưa mã vào URL, ảnh chụp màn hình, nhật ký hay tin nhắn.
3. Chọn **Local planning**, nhập mục tiêu và bấm **Ctrl+Enter**. Chờ trạng thái **Planning** rồi chọn **Stop mission**. Bấm **Ctrl+K** để tìm lại nhiệm vụ hoặc **Alt+N** để tạo bản nháp mới.

Dự án mẫu có một commit trống để bạn thử tạo worktree. Tên và email mẫu chỉ áp dụng cho commit đó. **Create worktree** tạo ngay nhánh và thư mục làm việc mới. Hủy chỉnh sửa hồ sơ không hoàn tác thao tác này. Nếu danh mục Cockpit trống thì không có mô hình để chọn.

Bấm **Ctrl+C** để dừng máy chủ. Để giữ lịch sử, chỉ chạy lại **lệnh khởi động cuối cùng** trong cùng cửa sổ terminal và ghép nối bằng mã mới. Với dự án của bạn, hãy truyền lần lượt đường dẫn tuyệt đối đến thư mục dữ liệu riêng, thư mục dự án và thư mục giao diện đã biên dịch. Đặt dữ liệu bên ngoài dự án, tách biệt với dữ liệu của ứng dụng khác. Máy chủ không cung cấp URL công khai.

## Phát triển và ghi công

[Cargo.toml](Cargo.toml) ở thư mục gốc quản lý máy chủ và giao diện. Chạy `cargo test --locked --manifest-path Cargo.toml` để kiểm thử Rust. Ứng dụng Windows tùy chọn dùng [manifest riêng](desktop/Cargo.toml) và cần WebView2. Xem thêm [kiểm thử trình duyệt](ui/README.md), [máy chủ cục bộ](crates/server/README.md) và [lịch sử chuyển đổi](MIGRATION.md).

Kế thừa mã nguồn T3 Code tại `ec6317f6c4c02d7ec77585dac1cae1b098fcc62a`. Copyright (c) 2026 T3 Tools Inc. Xem [giấy phép MIT](LICENSE) và [chính sách nhãn hiệu](TRADEMARK.md).
