<p align="center">
  <img src="./.github/readme/dreaming-harness.png" width="100%" alt="Dreaming Harness — một vầng trăng lưỡi liềm kéo con thuyền giấy qua biển mây" />
</p>

<p align="center"><em>Một giấc mơ tưởng như bất khả thi. Một cách làm phần mềm nhẹ nhàng hơn.</em></p>

**Dreaming Harness** là không gian làm việc để bạn giao việc cho nhiều AI lập trình, theo dõi những gì chúng thay đổi và quyết định khi nào có thể nhận kết quả.

Dự án bắt đầu từ một câu hỏi nhỏ. Nếu một người có thể cùng một nhóm AI làm ra phần mềm mình hằng mơ tới, liệu người đó có phải dành cả ngày để chuyển lời giữa các cửa sổ chat?

Mình muốn có thể gập máy vào buổi tối, sáng hôm sau mở lại và biết ngay việc nào đã xong, chỗ nào còn vướng và quyết định nào đang chờ mình. Đó là phần *Dreaming*. Còn *Harness* là những sợi dây nối mục tiêu, từng lượt làm việc và từng thay đổi trong mã nguồn lại với nhau.

> **Dreaming đang trong giai đoạn thử nghiệm.** Đây là dự án độc lập lấy [T3 Code](https://github.com/pingdotgg/t3code) làm lõi. T3 Tools không phát triển, bảo trợ hay duy trì bản này.

## Một lần làm việc cùng Dreaming

Giả sử bạn muốn thêm tính năng nhập danh bạ từ tệp CSV. Bạn tạo một **Mission** và ghi rõ một điều dễ bị bỏ sót. *“Nếu một dòng thiếu số điện thoại, vẫn phải giữ lại tên người đó.”*

1. **Lead** chia việc. Một AI viết phần đọc CSV, một AI làm màn hình xem trước. Hai việc có thể chạy song song trong hai Git worktree riêng. Bước tích hợp chờ cả hai hoàn thành.
2. **Engineer** nộp thay đổi kèm mã commit. **Reviewer** kiểm tra đúng phiên bản đó và phát hiện một liên hệ bị mất vì ô số điện thoại để trống.
3. **Lead** gửi yêu cầu sửa về đúng Engineer. Nếu luồng AI ban đầu còn hợp lệ, Lead có thể chọn tiếp tục ngay trong luồng ấy mà không cần chép lại cuộc hội thoại.
4. **Reviewer** kiểm tra lại dòng dữ liệu từng bị mất. **Lead** xem kết quả và quyết định có nhận bản sửa hay không.

Đây là ví dụ về quy trình Dreaming hướng tới. Các phần giao việc, kiểm tra và sửa lại đang được hoàn thiện. Khả năng tiếp tục một phiên còn phụ thuộc vào công cụ AI bạn dùng.

## Chính dự án này cũng là một thử nghiệm

**Toàn bộ phần phát triển riêng của Dreaming được vibe code bằng AI.** Mình mô tả điều muốn làm, dùng thử, chỉ ra chỗ chưa ổn và quyết định giữ lại điều gì. AI viết mã, đọc lại thay đổi, chạy thử và sửa lỗi.

Mình cũng muốn học từ những hệ thống cộng đồng đã xây dựng và dùng thành công. [T3 Code](https://github.com/pingdotgg/t3code) cung cấp nền tảng chạy các coding agent và quản lý hội thoại. [Git worktree](https://git-scm.com/docs/git-worktree) cho phép nhiều tác nhân làm việc trên cùng một dự án trong những thư mục riêng. [Agent Client Protocol](https://agentclientprotocol.com/) mở đường cho các công cụ khác nhau nói chuyện với cùng một giao diện.

Phần Dreaming thêm vào là cách tổ chức những tác nhân ấy thành một nhóm cùng theo đuổi một mục tiêu, có người làm, người kiểm tra và người quyết định.

## Chạy từ mã nguồn

Cần có Git, Node.js `26.13.1` và pnpm `12.14.0`. Các phiên bản được khai báo trong [package.json](./package.json).

```sh
git clone https://github.com/cocastsu-spec/Dreaming-harness.git
cd Dreaming-harness
pnpm install
pnpm dev:desktop
```

Để phát triển giao diện web cùng máy chủ, dùng `pnpm dev` thay cho `pnpm dev:desktop`. Khi muốn giao việc thật, hãy cấu hình công cụ AI và đăng nhập trên máy của bạn. Nên bắt đầu với một dự án thử nghiệm.

## Đọc mã nguồn

| Bạn muốn tìm hiểu | Bắt đầu từ |
| --- | --- |
| Tạo Mission, chia việc và xem bản nộp | [Workspace](./apps/web/src/components/workspace) |
| Giao việc, lưu trạng thái và kiểm tra kết quả | [Máy chủ Dreaming](./apps/server/src/slp) |
| Các lệnh và kiểu dữ liệu dùng chung | [Hợp đồng giữa giao diện và máy chủ](./packages/contracts/src/slp.ts) |
| Cách ứng dụng chạy trên máy tính | [Desktop](./apps/desktop) |

## Ghi công và giấy phép

Cảm ơn những người đã xây dựng T3 Code và các [thư viện mã nguồn mở](./third-party-licenses) mà Dreaming dựa vào. Mã nguồn được phát hành theo [giấy phép MIT](./LICENSE). Tên, logo và các tài sản thương hiệu của T3 Tools có [quy định sử dụng riêng](./TRADEMARK.md).

