# Đội 07: bộ kiểm định tham chiếu cục bộ

Đây là lát cắt độc lập bằng Rust cho sáu trách nhiệm nghiệm thu. CLI chạy ca công khai tổng hợp; không cấp quyền và không nghiệm thu sản phẩm. Không ghép vào workflow (03), context (04), hay provenance/release (08). Không đưa dữ liệu, kết quả hay seed held-out vào gói.

## Mốc

- Base thật: `a003fcdbf58c947d23d0a6be2eb57707e6ab3b0b`, tree `fc18e4dae6629b40d48d3c1c24fd1ee7cf97ac38`.
- #29 `b4b4fab49b83053922219d0f0a86d7f690c5aabe`, tree `830791733cf3cf1f033ab17a3ef36984785f39dd`: chỉ đối chiếu, không dùng làm base.
- Gói trước `57e87983` và hồ sơ RED của gói đó giữ riêng. SHA-256 ZIP trước: `3491212fd5f47c79a81e5eb81142f196d6c2cb4a314422e9583f97d928152b26`.

## Chạy lại tại thư mục gốc của ứng viên

```sh
out=$(mktemp -d)
rustc --version
rustc --edition=2021 --test tools/qualification/h7/lib.rs -o "$out/tests"
"$out/tests" --test-threads=1
rustc --edition=2021 --crate-name h7qual --crate-type lib tools/qualification/h7/lib.rs -o "$out/libh7qual.rlib"
rustc --edition=2021 --extern h7qual="$out/libh7qual.rlib" tools/qualification/h7/h7.rs -o "$out/h7"
"$out/h7" --list
"$out/h7" --fixture
```

`--fixture` chỉ xác nhận đối chứng tổng hợp khớp kỳ vọng. Không nhận case, lệnh, hay bằng chứng do model gửi. `--list` không chạy ca. Tham số lạ trả mã 2. Không lấy một chuỗi PASS/mã thoát để gắn nhãn sản phẩm.

## Phạm vi chưa có chứng cứ

Các module nhận dữ liệu khai báo từ caller/fixture. Chưa có nguồn chứng cứ được xác thực, kho oracle kín hay quy trình owner phê duyệt nối runtime. Không có thay đổi UI để quay video; preview phù hợp là CLI chạy thật. Windows/WebView2, provider thật, CI từ xa, UI/UX bản ghép, hiệu năng lạnh 100 ms/nóng 50 ms/tab 10 ms/RAM 100 MB, I/O và tải đồng thời: **NOT_RUN**. Không dùng số đo fixture để suy ra những mốc này.

Trước khi chấm bản ghép, Lead/08 cần chốt endpoint và cách tổng hợp cho tab 10 ms (nội dung sẵn sàng khác pixel đã hiển thị), cùng loại và phạm vi RAM cho 100 MB (không tính riêng tiến trình host khi có WebView2). [W3C Event Timing](https://www.w3.org/TR/2026/WD-event-timing-20261213/) giới hạn độ phân giải; video 60 fps không chứng minh 10 ms. [Mô hình tiến trình WebView2](https://learn.microsoft.com/microsoft-edge/webview2/concepts/process-model).
