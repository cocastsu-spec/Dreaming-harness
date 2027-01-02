# AUTHZ #54 / Codemode: bằng chứng lá, offline

Nền: Dreaming `00ad199233924fe147751d6c75cc66bce1311a8c`, tree
`6d363b9de7ea3cdd67f41ffd3116136955319caf`. Đây là leaf Rust độc lập,
không được link vào app, không đọc cấu hình hoặc nhật ký thật, không khởi chạy
tool, script, model, worker, tiến trình hay kết nối. Không biến TSV thành lệnh.

| Effect | Phần đã thêm, kết quả thực tế | Chưa chạy |
|---|---|---|
| L3-069 / L3-073 | Trả trạng thái từ snapshot fixture chỉ khi khớp namespace/tool/project/tab/generation. Cùng scope trả Deferred; tab hoặc generation khác, tên không khớp, trùng bản ghi trả Unknown. Không tạo declaration, không chạy công cụ. | Tìm qua Settings/pointer/bàn phím, schema/declaration thật: NOT_RUN. |
| L3-100 | Fixture dùng số byte, không nhận nội dung. Đúng giới hạn ghi Completed; vượt ghi RejectedOverLimit và không nhận lần cập nhật lại. | Tùy chọn script, token budget, chặn trước khi script chạy hoặc lưu output thật: NOT_RUN. |
| L3-101 | Bằng chứng offline: từ Pending sang Cancelled; từ chối kết quả đến muộn, ID sai, hoặc đổi lại trạng thái terminal. | Hủy worker/transport, mở lại phiên và xem output thật: NOT_RUN. |
| L3-070–072 / L3-074–075 | Không triển khai chạy script, loadout, worker admission, script workspace hay gọi model. | NOT_RUN. |

`Available` là trạng thái quan sát trong snapshot đã được cung cấp, **không** là
quyết định cấp quyền hay dispatch. `Receipt` không giữ payload, không lưu trữ,
không phải broadcast, không cưỡng chế bộ nhớ của producer và không thay cơ chế hủy.
Dữ liệu dự kiến nằm tại host được cấp scope. Nếu đội tích hợp chấp thuận đường
Settings, cần manifest snapshot từ owner, gắn revision và kiểm quyền ở thời điểm
thao tác; control có nút/menu, pointer + bàn phím. Không thêm UI giả để tuyên bố
đã chạy. Paired browser, product runtime, Windows/native và video đều NOT_RUN.

## Chạy lại

Rust/Cargo 1.100.1. Từ gốc repo dùng Cargo offline, ghi target sang thư mục riêng:

```sh
RUSTFLAGS="-D warnings" cargo test --locked --offline --manifest-path tools/qualification/team08-authz-codemode/Cargo.toml
RUSTFLAGS="-D warnings" cargo run --locked --offline --manifest-path tools/qualification/team08-authz-codemode/Cargo.toml --example receipt_demo
```

Kết quả fixture trước khi tích hợp: 5 test qua, chương trình bằng chứng xuất đúng:

```text
same-scope=Deferred
other-tab=Unknown
oversize=Ok(RejectedOverLimit)
cancelled=Ok(Cancelled)
late-result=Err(AlreadyTerminal)
```

## Nguồn và notice

Chỉ đọc tham khảo [Pi Codemode docs tại SHA 23b38e6](https://github.com/earendil-works/pi/blob/23b38e60d3506a7fefc2b31db65e680f4d7a8350/packages/coding-agent/docs/codemode.md)
về phân biệt tool deferred, giới hạn kết quả và tình trạng hủy. Đã kiểm
[giấy phép MIT và notice Earendil Inc. tại cùng SHA](https://github.com/earendil-works/pi/blob/23b38e60d3506a7fefc2b31db65e680f4d7a8350/LICENSE).
Rust mới, không sao chép văn bản/mã/tài sản, không chỉnh sửa mã donor,
không thêm dependency hoặc notice bên thứ ba vào mã.
