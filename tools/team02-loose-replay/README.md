# Team02 · Đối chứng loose và packed (chỉ fixture)

Base Dreaming `ea883c9a76177f7795d5ee7ed9984298fa925f08`, tree `a719a47ed155b26d78ca00ebdf2573042247ee93`. Ba module staged core, ticket guard và comparator được include từ đúng base; bản vá chỉ thêm thư mục fixture này. Không khai báo module trong app, không thêm dependency hay sửa repo thật.

## Chạy offline
Từ thư mục fixture trong checkout riêng, với Rustc 1.100.1, Git và Python 3/zlib có sẵn:

```sh
cd tools/team02-loose-replay
rustc --edition=2021 -D warnings --test replay.rs -o /tmp/team02-loose-replay-tests
/tmp/team02-loose-replay-tests --nocapture --test-threads=1
```

Driver tạo hai checkout chính giả với cùng commit, cùng OID hai blob và cùng thay đổi staged. Checkout thứ hai chạy `git repack -ad` và `git prune-packed` **trước khi** stage blob mới. Đối chứng độc lập xác nhận:

- Hai repo có kết quả `git diff --cached` không rỗng và giống từng byte. Trong repo packed, `git verify-pack -v` tìm đúng OID blob HEAD, tệp loose của OID đó không tồn tại, còn OID stage 0 có tệp loose và không có trong pack.
- Hai loose blob cho một diff; packed-only trả `Unsupported`, không trả diff rỗng hay lỗi thu hồi. Không gọi header, body hoặc Git fallback ở lượt preview packed. Đối chứng riêng cho `Unchanged` và `Denied` (thu hồi vé trước claim).
- Các lượt preview không thay đổi refs, index hay bytes ở tệp giả. Mọi lệnh Git dùng để tạo fixture hoặc kiểm chứng đều ngoài adapter. Python đo số byte nén kéo vào decoder, header giải nén và body; zero body không có nghĩa zero input nén hay zero dữ liệu đã đọc khi đóng băng fixture.

## Nguồn test-only và giới hạn
`staged_loose.rs` và `loose_fixture.py` là bản sao **byte-for-byte** từ checkpoint thử nghiệm Team02 `F0CU1P7A8MU` (`Team02-ea883c9-staged-loose-offline.zip`, SHA-256 `8c0a20763370dc28df61ed3d6e953ef5f3997d8e491764cc130f2f03df9b0692`). SHA-256 của seam: `4e5e663c783661d0ce6f9aa09963a67f28ce513c35b842dd5858739321cfd289`; decoder: `eeb475553c67b8b60cdfc3ffbfc4ac744bd801333d688ef9028410aa424716cf`. Driver dựa trên fixture cùng checkpoint. Không thêm mã nguồn mở hay dependency mới.

**HOLD tích hợp:** không có adapter an toàn cho repo thật, không nối UI/route/IPC/provider/prompt. Full Cargo, Windows và runtime thật **NOT_RUN**. Không đẩy nhánh. Tác giả fixture: `gpt-6.2-astra` / `ultra`.
