<p align="center">
  <img src="./.github/readme/dreaming-harness.png" width="100%" alt="Dreaming Harness — vầng trăng lưỡi liềm kéo con thuyền giấy qua biển mây" />
</p>

<p align="center"><strong>Một không gian làm việc cho cả nhóm AI lập trình.</strong><br/>
<em>Một giấc mơ tưởng như bất khả thi, được giữ lại bằng vài sợi dây thật nhẹ.</em></p>

<p align="center">
  <a href="./README.md">English</a> · <strong>Tiếng Việt</strong>
</p>
<p align="center">
  <a href="#bắt-đầu">Bắt đầu</a> ·
  <a href="#một-mission-cụ-thể">Cách hoạt động</a> ·
  <a href="#nền-tảng-mã-nguồn-mở">Tích hợp</a> ·
  <a href="#đọc-mã-nguồn">Đọc mã nguồn</a>
</p>

**Dreaming Harness** giúp bạn chia một tính năng cho nhiều AI lập trình, biết việc nào đang chờ việc nào và kiểm tra đúng commit mà từng AI nộp. Khi cần sửa, bạn có thể gửi nhận xét về đúng AI đã viết đoạn mã đó.

Mình muốn gập máy vào buổi tối, sáng hôm sau mở lại và biết ngay ba điều. *Đã thay đổi những gì? Việc nào còn vướng? Chuyện gì cần mình quyết định?* Giấc mơ là một mình vẫn có thể làm ra phần mềm đầy tham vọng mà không phải dành cả ngày chuyển lời giữa các cửa sổ chat.

> [!NOTE]
> **Bản thử nghiệm · D1.** Dreaming là dự án độc lập phát triển từ [T3 Code](https://github.com/pingdotgg/t3code). Đây là bản fork không chính thức. T3 Tools không tham gia phát triển, bảo trợ hay duy trì dự án. Quy trình đầy đủ vẫn đang được thử nghiệm với từng công cụ AI.

## Bắt đầu

Cài Git, Node.js `26.13.1` và pnpm `12.14.0`. Dự án quy định hai phiên bản này trong [package.json](./package.json).

```sh
git clone https://github.com/cocastsu-spec/Dreaming-harness.git
cd Dreaming-harness
pnpm install
pnpm dev:desktop
```

Để chạy giao diện web cùng máy chủ, dùng `pnpm dev` thay cho lệnh cuối. Muốn giao việc cho AI, hãy cấu hình công cụ bạn chọn trên máy chạy server. Nên bắt đầu với một dự án Git dùng để thử nghiệm.

**Hướng dẫn kết nối** · [Codex](./docs/user/providers-codex.md) · [Pi](./docs/user/providers-pi.md) · [ACP](./docs/user/providers-acp.md)

## Một Mission cụ thể

Một **Mission** gồm mục tiêu, các công việc cần làm và tiêu chí để quyết định khi nào có thể nhận kết quả. Giả sử bạn muốn thêm tính năng nhập danh bạ từ tệp CSV với một yêu cầu.

> Giữ lại mọi liên hệ, kể cả khi ô số điện thoại để trống.

```mermaid
flowchart LR
    M["Nhập danh bạ"] --> A["Đọc CSV"]
    M --> B["Làm màn hình xem trước"]
    A --> C["Kiểm tra hai phần cùng nhau"]
    B --> C
    C --> D{"Còn đủ liên hệ?"}
    D -->|Không| E["Gửi lỗi về tác giả"]
    E --> A
    D -->|Có| F["Lead duyệt bản sửa"]
```

| Vai trò | Công việc |
| --- | --- |
| **Lead** | Giao phần đọc CSV và màn hình xem trước cho hai Engineer. Bước tích hợp chờ cả hai phần được duyệt. |
| **Engineer** | Làm việc trong một Git worktree riêng rồi nộp commit để kiểm tra. |
| **Reviewer** | Thử đúng commit đã nộp với một dòng CSV thiếu số điện thoại. Một liên hệ biến mất. Reviewer ghi lại cách tái hiện lỗi và yêu cầu sửa. |
| **Lead** | Chuyển yêu cầu về đúng Engineer ban đầu. Khi Reviewer đã kiểm tra lại, Lead quyết định có nhận commit mới hay không. |

**Bạn có thể chọn tiếp tục luồng AI cũ.** Nếu công cụ AI hỗ trợ mở lại phiên và Dreaming xác minh được phiên đó, Lead có thể yêu cầu AI sửa ngay trong luồng cũ. Lượt chạy này có thể tiêu tốn hạn mức. Nếu chỉ ghi nhận yêu cầu sửa, hệ thống sẽ không gọi AI.

## Nền tảng mã nguồn mở

Dreaming bổ sung cách lập kế hoạch Mission, xác định thứ tự công việc, phân công và duyệt từng commit. Những phần còn lại dựa trên nhiều dự án của cộng đồng.

| Dự án | Vai trò trong Dreaming |
| --- | --- |
| [T3 Code](https://github.com/pingdotgg/t3code) | Cung cấp không gian làm việc, lịch sử hội thoại và hệ thống chạy các AI lập trình. |
| [Cockpit Tools](https://github.com/jlcodes99/cockpit-tools) | Ứng dụng tùy chọn, cài riêng trên Windows. [Cầu nối desktop](./apps/desktop/src/cockpit.ts) hiển thị tài khoản Codex, hạn mức đã lưu và cho phép mở Cockpit để quản lý tài khoản. |
| [OpenAI Codex](https://github.com/openai/codex) và [Pi](https://pi.dev) | Hai công cụ AI lập trình được kết nối qua [Codex app-server](./packages/effect-codex-app-server) và [bộ kết nối Pi](./packages/provider-pi). |
| [Agent Client Protocol](https://agentclientprotocol.com/) | Giao thức chung để kết nối [các công cụ AI tương thích khác](./packages/provider-acp). |
| [Git worktree](https://git-scm.com/docs/git-worktree) | Cho phép nhiều AI sửa cùng một dự án song song trong các thư mục riêng. |

Tài khoản hiện trong Cockpit **không tự động đăng nhập** vào Workspace. Bạn vẫn cần đăng nhập riêng với công cụ AI. Số liệu hạn mức đã lưu có thể chậm hơn mức sử dụng thực tế.

Ứng dụng desktop dùng [Electron](https://www.electronjs.org/). Giao diện dùng [React](https://react.dev/) và [TanStack Router](https://tanstack.com/router). Máy chủ dùng [Effect](https://effect.website/) và [SQLite](https://sqlite.org/).

## Đọc mã nguồn

| Bắt đầu từ | Nội dung |
| --- | --- |
| [Giao diện Workspace](./apps/web/src/components/workspace) | Lập kế hoạch, xem trạng thái công việc và duyệt bản nộp |
| [Quy tắc Mission](./apps/server/src/slp/domain/missions) | Quan hệ phụ thuộc, bằng chứng và tiêu chí nghiệm thu |
| [Tích hợp phía máy chủ](./apps/server/src/slp/integrations) | Giao việc cho AI, quyền dùng tài khoản và quản lý worktree |
| [Kiểu dữ liệu dùng chung](./packages/contracts/src/slp.ts) | Lệnh và dữ liệu trao đổi giữa giao diện với máy chủ |
| [Kiểm thử quy trình review](./apps/server/src/slp/SlpMissionReview.integration.test.ts) | Ví dụ về cách từ chối bản nộp, yêu cầu sửa và nghiệm thu |

## Dreaming được tạo ra thế nào?

**Toàn bộ mã viết riêng cho Dreaming đều được vibe code bằng AI.** Mình mô tả ý tưởng, dùng thử và quyết định giữ lại điều gì. Các AI viết mã, đọc lại thay đổi, chạy thử và sửa lỗi. Mã nguồn kế thừa và các thư viện thuộc về những cộng đồng đã xây dựng chúng.

Nếu gặp lỗi, bạn có thể [mở issue](https://github.com/cocastsu-spec/Dreaming-harness/issues) kèm hệ điều hành, công cụ AI đang dùng, các bước ngắn nhất để tái hiện lỗi và kết quả mong đợi. Hãy bỏ thông tin đăng nhập và dữ liệu riêng tư khỏi nhật ký trước khi đăng.

## Giấy phép

[MIT](./LICENSE) · [Ghi công bên thứ ba](./third-party-licenses) · [Quy định thương hiệu của dự án gốc](./TRADEMARK.md)
