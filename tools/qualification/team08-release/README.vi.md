# Team 08 · Release evidence offline · #29

Chương trình Rust mới dưới `tools/qualification/team08-release`, độc lập với workspace,
runtime Dreaming, UI và mọi workflow từ xa. Bản nền Git
`b4b4fab49b83053922219d0f0a86d7f690c5aabe`, tree `830791733cf3cf1f033ab17a3ef36984785f39dd`.
Candidate mới là **công cụ CLI**, không phải bản ghép ứng dụng R2. Không sửa
main, quyền workspace, oracle, UI, hay test/perf runner cũ. Số đếm đã có của
dự án không bị ghi đè.

| Phần | Hành vi đã thêm | Không kết luận từ đầu ra |
|---|---|---|
| 23 `src/f23.rs` | Đối chiếu danh sách check/nguồn đã ghim, các pha trước/sau và lần thử. Giữ đỏ ở retry; không cho giấy tờ sai nguồn, thiếu hoặc trạng thái skip nâng kết quả. | Không đọc GitHub trực tiếp, không chạy CI, không merge, publish hay ra verdict approval. |
| 24 `src/f24.rs` | So hai định danh build khai báo và hash các phần, tách static/runtime/di trú. Biên nhận migration phải khớp cặp ZIP+EXE; đối chứng sentinel không được ghi đè. | Không build installer, chạy Windows, sửa DB hoặc chứng minh hai build độc lập chỉ từ ID. |
| 33 `src/f33.rs` | Đọc và băm các vai trò tệp cố định trong staging cục bộ Linux x86_64; kiểm kích thước, loại tệp và SHA-256 đã biết. | Không xác minh nội dung ZIP, chữ ký, trust root, dependency thực sự được link, staging không đồng thời hay kết quả Windows. |
| 35 `src/f35.rs` | Đọc manifest tổng hợp allowlist; khai báo lạ, trùng hoặc lớp bị cấm không được chấp nhận; không lặp đầu vào thô. | Không quét log/video/ZIP thật, quyết ACL, lưu giữ, xóa hay cho phép phát hành. Chỉ nhận `fixture`. |
| 36 `src/f36.rs` | Kiểm sổ đo Linux sạch, tách cold100/warm50/tab10/RAM100; xuất p50/p95/p99/max/misses và giữ mẫu RED. | Không chạy benchmark ứng dụng; không chấm P20/R2, native Windows, I/O/concurrency hoặc chi phí thật. Điểm đo ở đây là proxy/đơn vị đã nêu, chưa phải hợp đồng đã duyệt cho bản ghép. |
| 46 `src/f46.rs` | Ghép kế hoạch ca đã ghim với biên nhận thực hiện, tách retry/fixture/thiếu và tham chiếu oracle. | Đội 07 vẫn sở hữu oracle, Lead giữ quyết định nghiệm thu. Không gọi app/provider. |

### Cách chạy đúng bản

Rust/Cargo 1.100.1 đã được sử dụng. Khóa crate `sha2 0.10.9` và tất cả dependency
transitive khớp phiên bản, checksum tại lock #29. Nếu chưa có cache, nạp dependency
được cấp bằng `cargo fetch --locked` riêng. Chạy thử và build sau đó không cần mạng:

```sh
RUSTFLAGS='-D warnings' cargo test --locked --offline
RUSTFLAGS='-D warnings' cargo test --release --locked --offline
RUSTFLAGS='-D warnings' cargo build --release --locked --offline
```

CLI nhận một header TSV bắt buộc (kết thúc LF), sau đó là body riêng cho từng field
(định dạng khai báo ở đầu file Rust tương ứng). Chỉ dùng byte ASCII, TAB, LF; tổng
tối đa 2 MiB, mỗi dòng tối đa 4096 byte. Các pin đối chiếu phải đến từ đầu mối độc
lập đã duyệt, không trích từ chính tệp đang kiểm tra:

```text
TEAM08-RELEASE-V1<TAB>FIELD<TAB>COMMIT<TAB>TREE<TAB>BUILD_SHA256<TAB>fixture|recorded
team08-release-evidence FIELD COMMIT TREE BUILD_SHA256 fixture [FIELD_ARGS...] < receipt.tsv
team08-release-evidence FIELD COMMIT TREE BUILD_SHA256 recorded EXACT_RECEIPT_SHA256 [FIELD_ARGS...] < receipt.tsv
```

`EXACT_RECEIPT_SHA256` bao gồm **header và body nguyên byte**; sửa một byte hoặc
bọc lại cho build khác đều không khớp. Pin không phải chữ ký hay tự chứng minh
ai thu dữ liệu. Field 23 cần SHA-256 kế hoạch độc lập, field 46 cần SHA-256 kế hoạch
và tùy chọn SHA-256 receipt Team07 độc lập. Field 33 cần đường dẫn thư mục staging
cục bộ riêng, và BUILD_SHA256 ở field này chính là digest của portable ZIP.
Không chạy field33 trên staging do người khác có thể ghi hoặc đang bị sửa.

Chạy trực tiếp CLI với fixture tổng hợp có trong gói, không dùng app mock hay UI giả:

```sh
C=b4b4fab49b83053922219d0f0a86d7f690c5aabe
T=830791733cf3cf1f033ab17a3ef36984785f39dd
B=$(printf '%064d' 1)  # ID chỉ dành cho demo tổng hợp; không phải hash bản phát hành
{ printf 'TEAM08-RELEASE-V1\t35\t%s\t%s\t%s\tfixture\n' "$C" "$T" "$B"
  cat fixtures/f35-complete.body.tsv
} | ./target/release/team08-release-evidence 35 "$C" "$T" "$B" fixture
```

Dự kiến exit 3, `status=NOT_RUN`, `suite_fixture_result=READY`. Đổi khai báo
`video WITHHELD` thành `video DECLARED` trong bản sao fixture để xem exit 1 / RED.
Dùng `fixtures/f36-bounds.body.tsv` với field 36 để thử đúng biên và quá biên.
Bài CLI đầu-cuối ở `tests/cli.rs`. Các module có kiểm thử synthetic và đối chứng riêng.
Output chỉ gồm số đếm và mã/nhãn; lỗi không echo thô. Bộ kiểm tra cú pháp output
không phải scanner DLP cho mọi dữ liệu. Chỉ đọc báo cáo đầy đủ có ba dòng footer
`suite_scope`, `suite_evidence_kind`, `suite_publication` và mã thoát cùng nhau;
mã 0 chỉ là receipt check READY/PASS, 1 RED, 2 invalid hoặc lỗi I/O, 3 thiếu hoặc
NOT_RUN. Không dùng output một phần khi có lỗi ghi. Kết quả fixture dương bị giữ
NOT_RUN ở mức cổng; fixture đỏ vẫn là RED *của fixture*, không phải verdict sản phẩm.

Không có thay đổi giao diện; preview thích hợp là chạy lệnh thực tế trên CLI, vì
thế không tạo video mới cho lát cắt này. Video R2, benchmark R2 và Cold100 cũ giữ
nguyên, không thay thế bằng chứng mốc #29. Windows/WebView2, live provider, thử ký,
hành vi app tích hợp, tải đồng thời và di trú runtime thực còn **NOT_RUN**. Không
dùng fixture hay đầu ra CLI để gắn PASS sản phẩm. Xem `RESEARCH.vi.md` để đối chiếu
nguồn và ranh giới của sáu phần. Code mới theo MIT của repo; không có bản sao
implementation OSS, chỉ có dependency SHA-256 đã ghim.
