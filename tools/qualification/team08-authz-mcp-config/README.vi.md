# Team 08 · AUTHZ #54 · L3-043

**PASS_OFFLINE_ONLY**: leaf Rust đọc một cặp trạng thái đã được phân loại.
Không phải gate cấp quyền, không ghi cấu hình, không kết nối server và không
được gọi từ sản phẩm. Chưa hoàn thành hiệu ứng L3-043 trên Dreaming.

## Hành vi đã kiểm

- Chính sách và quan sát phải khớp chính xác project, tab, server và generation.
  Không có chính sách/quan sát hợp lệ thì trả “Status unknown”; không fallback.
- Từ chối/thu hồi thắng kết quả kết nối, kể cả kết quả thành công trước đó.
- Chỉ enum có thể đi vào trường trạng thái. Đầu ra là nhãn cố định, không mang
  chuỗi lỗi, header, credential, argv, đường dẫn, URL hay payload. CLI từ chối
  mọi đối số, không lặp lại đầu vào. Không có gói phụ thuộc hay transport.
- Đây là thuật toán chiếu trạng thái, không xác thực nguồn dữ liệu. Native owner
  cần cung cấp cặp chính sách/quan sát nguyên tử, mới và đã xác minh. Nguồn không
  thể xác minh phải trả unknown thay vì chuyển quan sát hiện có sang quyền mới.

## Expected / actual

Base: `00ad199233924fe147751d6c75cc66bce1311a8c`.
Tree nền: `6d363b9de7ea3cdd67f41ffd3116136955319caf`.
Định danh commit/tree vá và SHA-256 patch ghi trong biên bản bàn giao.

Linux x86_64, Cargo/rustc 1.100.1, không yêu cầu install hay network.
Chạy tại thư mục leaf với toolchain đã xác minh:

```sh
RUSTFLAGS='-D warnings' cargo test --locked --offline
cargo run --locked --offline --quiet
```

| Ca | Expected | Actual |
| --- | --- | --- |
| Trùng đủ phạm vi, được phép | Chỉ trạng thái hữu hạn | Ready/Offline/Connecting/Failed/Unsupported theo fixture, PASS |
| Thiếu policy hoặc quan sát; sai project/tab/server; cũ/mới hơn generation | Unknown, không đọc lại server | Status unknown, PASS |
| Từ chối/thu hồi trước snapshot cũ | Denied/Revoked, không thấy kết quả cũ | Access denied/Access revoked, PASS |
| ID 0 hoặc đối số mang sentinel credential | Từ chối; không echo input | ID bị loại; CLI exit 2, stdout rỗng, thông báo cố định, PASS |

Số test thực thi: 4 test tích hợp, không có ignore. CLI không mở kết nối,
không nhập cấu hình người dùng. Settings hiện có chỉ Appearance và Keyboard
shortcuts ở `crates/dreaming-web/src/view/settings.rs`; không sửa Settings,
route, wire, Store, boot hay phần đội khác. Không dựng UI demo thay thế.

| Venue chưa kiểm | Trạng thái |
| --- | --- |
| Settings → MCP, pointer/keyboard, preview/video | NOT_RUN: không có mục MCP tương ứng trên #54, leaf chưa nối app |
| Native Windows/WebView2, Linux product runtime | NOT_RUN: không nối runtime |
| MCP thật, quyền admin, OAuth, đăng ký server | NOT_RUN: ngoài lát đọc và không cấp quyền thực |
| Asset hash | N/A: không tạo/chạm asset UI; chỉ patch Rust và test |

Các effect còn lại của lane L3-038–042,044–049,061–068,102–103,122–123
chỉ được phân công; chưa triển khai. L3-043 đã có leaf, không nhận tính năng
native hoặc hiệu ứng hoàn chỉnh.

## Donor / notice

Chỉ tham khảo, Rust và tests viết mới; không copy tài sản, code, schema, secret
hay thêm dependency. Tham khảo ý tưởng tách màn hình trạng thái khỏi kết nối
và thay đổi cấu hình:

- `earendil-works/pi@23b38e60d3506a7fefc2b31db65e680f4d7a8350:packages/coding-agent/docs/mcp.md#L75-L103`.
- `earendil-works/pi@23b38e60d3506a7fefc2b31db65e680f4d7a8350:packages/coding-agent/src/extensions/mcp/ui.ts#L75-L167`.
- Donor MIT, Copyright (c) 2026 Earendil Inc., tại
  [LICENSE bản pin](https://github.com/earendil-works/pi/blob/23b38e60d3506a7fefc2b31db65e680f4d7a8350/LICENSE).
  Không có code donor được phân phối trong patch.
