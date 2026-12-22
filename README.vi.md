# Dreaming Harness

[English](README.md) · [Windows](#windows) · [Linux](#linux) · [Kết nối](#connect) · [Ứng dụng Windows](desktop/README.md)

Dreaming là ứng dụng lập trình viết bằng Rust với giao diện Rust/WebAssembly. Chọn **New chat** (Alt+C) để làm việc trực tiếp với Codex hoặc Claude Code đã cấu hình, không cần tạo Mission hay bật SLP. **New mission** (Alt+N) dành cho quy trình khác. Chế độ **Local planning** trong đó chỉ lưu mục tiêu, không gọi mô hình.

### Bắt đầu trong ứng dụng Windows

1. Mở **Dreaming.exe**, bấm **Ctrl+O** và chọn thư mục dự án tin cậy. Dịch vụ chạy ngay trong ứng dụng. Bỏ qua phần ghép nối trình duyệt bên dưới.
2. **Chưa có tài khoản AI?** Với một dự án Git thông thường, chọn **Project → Allow local status…**, xác nhận thư mục, mở **New chat** và bấm **Check Git changes**. Thao tác này chỉ cho phép đọc trạng thái Git, không cấp quyền sửa. Bấm lại ngay tại đó để so sánh trạng thái với lần kiểm trước. Tệp có thể đổi nội dung mà trạng thái vẫn là **Modified**. [Giới hạn và cách thu hồi](desktop/README.md#check-local-changes-without-granting-project-edits).
3. **Muốn trò chuyện?** Đăng nhập riêng trong CLI. Vào **Providers**, chọn tệp thực thi tin cậy nằm ngoài dự án. Trong **New chat**, kiểm tra đúng người nhận trước khi gửi. **Local models** lấy danh sách từ Codex CLI, không đảm bảo tài khoản có quyền dùng hay còn hạn mức.
4. **Muốn Codex sửa tệp?** Đọc [phạm vi quyền](docs/core/a3-direct.md#read-edit-and-decide) trước. Chỉ ứng dụng desktop mới cho phép cấp quyền này. Khi đã được cấp quyền sửa, Codex có thể chạy lệnh, sửa hoặc xóa tệp mà không hỏi lại từng lệnh. Nên dùng dự án thử, đối chiếu thay đổi Git thật và kết quả kiểm thử với bản vá do CLI báo.

**Dừng trong chat trực tiếp với Codex:** Khi bạn bấm **Stop turn**, dòng **Interrupt requested.** chỉ cho biết Dreaming đã nhận yêu cầu dừng. Hãy xem trạng thái cuối. Nếu Codex báo hoàn tất hoặc bạn bị mất kết nối, chưa thể coi tác vụ đã hủy. Dừng không hoàn tác thay đổi. Hãy kiểm tra các tệp trước khi gửi lại.

**Đổi CLI khi đang viết:** nếu có nội dung quan trọng, hãy hủy và sao chép trước. Khi kết nối lại đúng dự án và hội thoại, mở **Unsent draft · Review before using** rồi chọn **Insert into empty composer** để lấy lại nội dung. Hãy kiểm tra lại người nhận, model và quyền trước khi gửi. Bản nháp chỉ được giữ trong cửa sổ này; nếu xác minh thất bại hoặc bạn đóng ứng dụng, nội dung có thể mất.

Việc chạy trên Windows/WebView2 và lập trình bằng mô hình thật vẫn cần kiểm chứng riêng. Biên dịch được ứng dụng, kết nối được CLI hay nhận phản hồi xong chưa có nghĩa là mã đã qua kiểm thử.

Đây là dự án không chính thức phát triển từ mã nguồn T3 Code. Dự án không trực thuộc, không được bảo trợ và không do T3 Tools, Inc. bảo trì.

## Lấy mã nguồn

Cài [Git](https://git-scm.com/downloads/) và [Rust stable qua rustup](https://rustup.rs/). Quá trình biên dịch không cần trình quản lý gói JavaScript. Mở terminal tại thư mục riêng của bạn. Các lệnh bên dưới dùng thư mục đầu ra mặc định của Cargo và biên dịch cả máy chủ lẫn giao diện từ cùng một phiên bản. Nếu có lỗi, dừng tại bước đó.

**Chọn một cách lấy mã nguồn.** Nếu dùng bản cơ sở từ `main`, chạy khối lệnh ngay dưới đây. Nếu cần Rust WIP đã ghim, **bỏ qua khối clone này** và làm theo mục **Tùy chọn: dựng bản Rust WIP đúng commit từ mã nguồn** trong phần Windows.

```sh
git clone --depth 1 --branch main https://github.com/cocastsu-spec/Dreaming-harness.git
cd Dreaming-harness
```

## Windows

**Đã có bản Windows?** Giải nén toàn bộ thư mục, giữ tệp DLL đi kèm cạnh **Dreaming.exe** rồi nhấp đúp vào ứng dụng. Máy cần có WebView2. Không cần mở terminal hay nhập mã. Chọn **Project → Open project folder…** để đổi thư mục. Khi mở lại, Dreaming khôi phục dự án vừa dùng. Xem [hướng dẫn desktop](desktop/README.md).

Mở **Developer PowerShell** với [MSVC C++ Build Tools](https://learn.microsoft.com/en-us/windows/dev-environment/rust/setup), Windows SDK và Rust stable bản MSVC. Chạy trên trình duyệt **không cần WSL** và không phải biên dịch Tauri. Đây là hướng dẫn biên dịch từ mã nguồn, chưa phải kết quả kiểm thử trên Windows hay WebView2.

### Tùy chọn: dựng bản Rust WIP đúng commit từ mã nguồn

Lệnh clone ở trên lấy bản cơ sở từ `main`. Nếu cần dựng đúng bản Rust WIP bên dưới, hãy chạy các lệnh này trong Developer PowerShell từ một thư mục cha riêng, nơi chưa có `Dreaming-harness-rust-wip`. Bản clone mới giữ đủ lịch sử để kiểm tra commit đã ghim ngay cả khi nhánh có commit mới. Không chạy các bước này trong checkout đang dùng.

```powershell
git clone --no-checkout --single-branch --branch rust-wip https://github.com/cocastsu-spec/Dreaming-harness.git Dreaming-harness-rust-wip
if ($LASTEXITCODE -ne 0) { throw 'Clone failed' }

$Repo = 'Dreaming-harness-rust-wip'
$Pin = '8ea86cd059ca21982e0219f5184500ebe156ca24'
$Branch = git -C $Repo branch --show-current
if ($LASTEXITCODE -ne 0 -or $Branch -ne 'rust-wip') { throw 'Wrong source branch' }
git -C $Repo merge-base --is-ancestor $Pin refs/remotes/origin/rust-wip
if ($LASTEXITCODE -ne 0) { throw 'Pin not reachable from origin/rust-wip' }

git -C $Repo switch --detach $Pin
if ($LASTEXITCODE -ne 0) { throw 'Checkout failed' }
$Commit = git -C $Repo rev-parse --verify HEAD
if ($LASTEXITCODE -ne 0 -or $Commit -ne $Pin) { throw 'Wrong HEAD' }
Set-Location -LiteralPath $Repo
```

Commit đã ghim là snapshot mã nguồn để tái lập, không phải bản Rust WIP mới nhất. Lệnh kiểm tra nhánh chạy trước khi ghim commit. Sau đó, HEAD tách khỏi nhánh là trạng thái dự kiến: bản dựng dùng đúng commit này thay vì commit mới nhất của nhánh. Chỉ tiếp tục các bước biên dịch bên dưới khi cả hai kiểm tra đều đạt. Việc ghim nguồn hay biên dịch thành công không chứng minh ứng dụng đã chạy đạt trên Windows/WebView2 hoặc gói phát hành Windows đã được nghiệm thu.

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
3. Chọn **New mission**, sau đó **Local planning**, nhập mục tiêu và bấm **Ctrl+Enter**. Chờ trạng thái **Planning** rồi chọn **Stop mission**. Bấm **Ctrl+K** để tìm lại nhiệm vụ hoặc **Alt+N** để tạo bản nháp mới.

Dự án mẫu có một commit trống để bạn thử tạo worktree. Tên và email mẫu chỉ áp dụng cho commit đó. **Create worktree** tạo ngay nhánh và thư mục làm việc mới. Hủy chỉnh sửa hồ sơ không hoàn tác thao tác này. Danh mục Cockpit trống không cung cấp gợi ý mô hình. Bạn vẫn có thể dùng **Local models** với Codex CLI đã cấu hình.

Bấm **Ctrl+C** để dừng máy chủ. Để giữ lịch sử, chỉ chạy lại **lệnh khởi động cuối cùng** trong cùng cửa sổ terminal và ghép nối bằng mã mới. Với dự án của bạn, hãy truyền lần lượt đường dẫn tuyệt đối đến thư mục dữ liệu riêng, thư mục dự án và thư mục giao diện đã biên dịch. Đặt dữ liệu bên ngoài dự án, tách biệt với dữ liệu của ứng dụng khác. Máy chủ không cung cấp URL công khai.

## Phát triển và ghi công

[Cargo.toml](Cargo.toml) ở thư mục gốc quản lý máy chủ và giao diện. Chạy `cargo test --locked --manifest-path Cargo.toml` để kiểm thử Rust. Ứng dụng Windows tùy chọn dùng [manifest riêng](desktop/Cargo.toml) và cần WebView2. Xem thêm [kiểm thử trình duyệt](ui/README.md), [máy chủ cục bộ](crates/server/README.md) và [lịch sử chuyển đổi](MIGRATION.md).

Kế thừa mã nguồn T3 Code tại `ec6317f6c4c02d7ec77585dac1cae1b098fcc62a`. Copyright (c) 2026 T3 Tools Inc. Xem [giấy phép MIT](LICENSE) và [chính sách nhãn hiệu](TRADEMARK.md).
