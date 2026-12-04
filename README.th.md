# sap-abap-mcp

[English](README.md) | **ภาษาไทย (Thai)**

**SAP ABAP ADT MCP Server** ที่พัฒนาด้วยภาษา Rust (สื่อสารผ่าน `stdio`) ขนาดเล็ก รวดเร็ว ปลอดภัย รองรับการเชื่อมต่อทั้งแบบ **HTTP/HTTPS** และ **Dynamic RFC**, เชื่อมต่อ **ABAP Test Cockpit (ATC)**, ตรวจสอบ **Transport Request**, พร้อมระบบป้องกันการแก้ไขโค้ดโดยไม่ตั้งใจ

เผยแพร่ภายใต้สัญญาอนุญาต [MIT License](LICENSE)

---

## จุดเด่นของเวอร์ชัน Rust

- **Binary เดียวจบ (Single Static Binary):** ไม่ต้องติดตั้ง Node.js, Python หรือ Runtime อื่นเพิ่มเติม
- **ประหยัดทรัพยากร:** ใช้ RAM น้อย (โดยทั่วไป **< 15 MB**) และเริ่มทำงานผ่าน MCP `stdio` ได้ทันที
- **รองรับทั้ง HTTP และ RFC ในไฟล์เดียว:** สลับใช้งานระหว่าง S/4HANA (HTTP/HTTPS) และ ECC / BASIS รุ่นเก่า (`SADT_REST_RFC_ENDPOINT` ผ่าน RFC) ด้วยพารามิเตอร์ `--connection-type`
- **หนึ่ง Binary ต่อได้หลายเครื่อง SAP:** ใช้ไฟล์ `.exe` / Binary เดียวกันชี้ไปยัง `.env` ของ DEV, QAS หรือ PRD พร้อมตั้งค่าระดับความปลอดภัยแยกตามเครื่องได้

---

## ความสามารถหลัก (Features)

- **รองรับ 2 ช่องทางการเชื่อมต่อ (`http` / `rfc`):**
  - `http`: เชื่อมต่อ ADT REST ผ่าน HTTP/HTTPS แบบ Async (`reqwest` ใช้ Windows Schannel บน Windows และ `rustls` บน Linux/macOS) พร้อมจัดการ CSRF Token/Cookie อัตโนมัติ และมี `--insecure` สำหรับ Self-signed Certificate
  - `rfc`: โหลด SAP NetWeaver RFC SDK แบบ Dynamic (`libloading`) เพื่อเรียก `SADT_REST_RFC_ENDPOINT` สำหรับเครื่อง ECC หรือระบบที่ติดปัญหา HTTP Lock (เช่น HTTP 423)
- **ระบบป้องกันความปลอดภัยในตัว (`SafetyPolicy`):**
  - `--readonly`: ปิดการใช้งานการเขียน/Activate ทั้งหมด และซ่อน Write Tools ออกจากรายการ `tools/list` ของ MCP Client
  - `--write-packages`: จำกัด Package ที่อนุญาตให้แก้ไข (ค่าเริ่มต้น: `Z*,Y*,$TMP` รองรับ wildcard `*` ต่อท้าย)
  - `--require-transport`: บังคับระบุหมายเลข Transport Request สำหรับ Package ที่ไม่ใช่ Local (`$...`) (ค่าเริ่มต้น: `true`)
  - **ป้องกันการแก้ SAP Standard:** บล็อกการเขียน/Activate วัตถุมาตรฐานของ SAP ที่ไม่ได้อยู่ใน Namespace ของลูกค้า (`Z*`, `Y*`, `/NAMESPACE/`) เสมอ
  - **Safe Write Pipeline:** ทุกครั้งที่เรียก `WriteSource` จะตรวจ `SafetyPolicy` -> รัน `SyntaxCheck` -> `LOCK` -> อัปโหลดโค้ด (`PUT`) -> รับประกัน `UNLOCK` เสมอ (แม้เกิดข้อผิดพลาด) -> Activate (ถ้าสั่ง)
- **ระบบ ATC เชิงลึก:**
  - `AtcRunCheck` และ `AtcGetWorklist` ดึงข้อมูลโค้ดรอบบรรทัดที่พบปัญหา (`include_code_snippets`), รายละเอียด Syntax และคำแนะนำในการ suppress เช่น `#EC` / `##` จากเอกสาร ADT (`include_doc_hints`)
- **ตรวจสอบ Transport และตรวจ ATC ก่อน Release:**
  - `TransportList` (`E070`/`E07T`) และ `TransportGet` (ดู Task, รายการ Object ใน `E071`, สถานะ Lock และแจ้งเตือน Object ที่ยัง Inactive)
  - `AtcRunTransport` รัน ATC ตรวจ ABAP Object ทั้งหมดที่อยู่ใน Transport Request หรือ Task ครบจบในคำสั่งเดียวก่อนกด Release

> **ข้อควรทราบเรื่องลิขสิทธิ์ SAP NW RFC SDK:** ไฟล์ไลบรารีของ SAP NetWeaver RFC SDK (`sapnwrfc.dll` บน Windows, `libsapnwrfc.so` บน Linux, `libsapnwrfc.dylib` บน macOS และไฟล์ ICU ที่มาคู่กัน) เป็นซอฟต์แวร์ลิขสิทธิ์ของ **SAP SE** จึง **ไม่มีการรวมไฟล์เหล่านี้ไว้ใน Repository หรือ Release Binary** โปรแกรมจะโหลดไฟล์แบบ Dynamic ตอนรันเฉพาะเมื่อเลือกใช้ `--connection-type=rfc` เท่านั้น

---

## การติดตั้ง (Installation)

### วิธีที่ 1: ดาวน์โหลดไฟล์พร้อมใช้งาน (GitHub Releases)

ดาวน์โหลดไฟล์สำหรับระบบปฏิบัติการของคุณจากหน้า **Releases** ตรวจสอบค่า `.sha256` แล้วแตกไฟล์ `sap-abap-mcp` (หรือ `sap-abap-mcp.exe` บน Windows) ไปวางในโฟลเดอร์ที่อยู่ใน `PATH`:

- Windows: `x86_64-pc-windows-msvc` (`.zip`)
- Linux: `x86_64-unknown-linux-gnu` (`.tar.gz`)
- macOS (Apple Silicon): `aarch64-apple-darwin` (`.tar.gz`)

### วิธีที่ 2: Build จาก Source Code

ต้องมี Rust toolchain เวอร์ชัน Stable (`1.75+` แนะนำ):

```bash
cargo build --release
```

ไฟล์ที่ได้จะอยู่ที่ `target/release/sap-abap-mcp` (หรือ `target\release\sap-abap-mcp.exe` บน Windows)

### สิ่งที่ต้องเตรียมเพิ่มเติมเฉพาะโหมด RFC (`--connection-type=rfc`)

โหมด HTTP/HTTPS (`--connection-type=http`) สามารถใช้งานได้ทันทีโดยไม่ต้องติดตั้งไลบรารีภายนอก

หากต้องการใช้ `--connection-type=rfc`:

1. ดาวน์โหลด **SAP NetWeaver RFC SDK** (64-bit ให้ตรงกับตัวโปรแกรม) จาก SAP Support Portal (ต้องมี SAP License)
2. ทำให้ระบบมองเห็นไฟล์ shared libraries (`sapnwrfc.dll` / `libsapnwrfc.so` / `libsapnwrfc.dylib` พร้อมไฟล์ ICU ทั้งชุด) โดยเลือกทำอย่างใดอย่างหนึ่ง:
   - ตั้งค่า Environment Variable ชื่อ `SAPNWRFC_HOME` ชี้ไปยังโฟลเดอร์ SDK (ที่มีโฟลเดอร์ย่อย `lib/`), หรือ
   - เพิ่มโฟลเดอร์ `lib` ของ SDK เข้าไปใน `PATH` (Windows), `LD_LIBRARY_PATH` (Linux), หรือ `DYLD_LIBRARY_PATH` (macOS)
3. ตรวจสอบว่า User ใน SAP มีสิทธิ์ `S_RFC` สำหรับฟังก์ชัน `SADT_REST_RFC_ENDPOINT` รวมถึงสิทธิ์ ADT/ATC/CTS ตามปกติ

---

## การตั้งค่า (Configuration)

สร้างไฟล์ `.env` ไว้นอกโฟลเดอร์ Git Repository (ดูตัวอย่างจาก [`.env.example`](.env.example)):

```env
SAP_URL=http://sap-host.example.com:8000
SAP_CLIENT=100
SAP_USERNAME=DEVELOPER
SAP_PASSWORD=CHANGE_ME
SAP_LANGUAGE=EN

# ช่องทางการเชื่อมต่อ: "http" หรือ "rfc"
SAP_CONNECTION_TYPE=http

# เลข System Number สำหรับ RFC (ถ้าไม่ใส่จะคำนวณจาก port เช่น 8081 -> 81)
# SAP_SYSNR=00
```

> **คำเตือนด้านความปลอดภัย:** ห้าม commit ไฟล์ `.env` หรือรหัสผ่านจริงเข้า Git โดยเด็ดขาด ดูแนวทางเพิ่มเติมใน [SECURITY.md](SECURITY.md)

### พารามิเตอร์ CLI ทั้งหมด (CLI Flags)

ตรงตามโครงสร้างใน [`src/config.rs`](src/config.rs):

| Flag | Env Var | ค่าเริ่มต้น | คำอธิบาย |
|---|---|---|---|
| `--env-path <PATH>` | `SAP_ENV_PATH` | — | Path ไปยังไฟล์ `.env` ที่มี `SAP_URL`, `SAP_CLIENT`, `SAP_USERNAME`, `SAP_PASSWORD`, `SAP_LANGUAGE` |
| `--connection-type <http\|rfc>` | `SAP_CONNECTION_TYPE` | `http` | รูปแบบการเชื่อมต่อ: `http` (ADT REST ผ่าน HTTP/HTTPS) หรือ `rfc` (`SADT_REST_RFC_ENDPOINT`) |
| `--sysnr <XX>` | `SAP_SYSNR` | คำนวณจาก Port (`80XX -> XX`, อื่นๆ `00`) | ระบุ System Number 2 หลักสำหรับโหมด RFC |
| `--readonly` | — | `false` | เปิดโหมดอ่านอย่างเดียว (ปิดและซ่อนเครื่องมือเขียน/Activate ออกจาก `tools/list`) |
| `--write-packages <LIST>` | — | `Z*,Y*,$TMP` | รายชื่อ Package ที่อนุญาตให้แก้ไข คั่นด้วยเครื่องหมาย `,` (รองรับ `*` ต่อท้าย) |
| `--require-transport <true\|false>` | — | `true` | บังคับระบุ Transport Request เมื่อแก้ไข Object ใน Package ที่ไม่ใช่ `$` |
| `--insecure` | — | `false` | ข้ามการตรวจสอบ TLS Certificate สำหรับ SAP HTTPS ที่ใช้ Self-signed |
| `--timeout-secs <N>` | — | `30` | Timeout ของคำขอ HTTP เป็นวินาที (ขั้นต่ำ `1`) |
| `--enho-runner-class <NAME>` | `SAP_ENHO_RUNNER_CLASS` | `ZCL_ENH_SOURCE_RUN` | ชื่อ ABAP helper class (`$TMP`, `IF_OO_ADT_CLASSRUN`) สำหรับ `EnhancementRead` / `EnhancementUpdate` |
| `--enable-enho-write` | — | `false` | Flag แบบ opt-in เพื่อเปิดใช้งาน `EnhancementUpdate` (ใช้เฉพาะ DEV เท่านั้น และจะถูกปิดเสมอถ้าใส่ `--readonly`) |
| `--disable-sql` | `SAP_DISABLE_SQL` | `false` | ปิดการใช้งาน `RunSqlQuery` ทั้งหมดและซ่อนออกจาก `tools/list` (แนะนำอย่างยิ่งบน QAS/PRD หรือระบบที่มีข้อมูลจริง/ข้อมูลส่วนบุคคล) |
| `--sql-allowed-tables <LIST>` | `SAP_SQL_ALLOWED_TABLES` | *(ว่าง = อนุญาตทั้งหมด)* | รายชื่อตารางที่อนุญาตให้ `RunSqlQuery` อ่าน คั่นด้วย `,` (รองรับ `*` ต่อท้าย เช่น `T000,DD02*,TSTC`) |
| `--sql-blocked-tables <LIST>` | `SAP_SQL_BLOCKED_TABLES` | *(ว่าง)* | รายชื่อตารางที่ห้าม `RunSqlQuery` อ่าน คั่นด้วย `,` (รองรับ `*` ต่อท้าย และตรวจก่อน allowlist เสมอ เช่น `PA0*,USR02`) |

---

## รายการ MCP Tools ทั้ง 19 ตัว

### 1. เครื่องมืออ่าน ค้นหา ตรวจ ATC และ Transport (16 ตัว — เปิดใช้งานเสมอ)

| ชื่อ Tool | หน้าที่ | พารามิเตอร์ |
|---|---|---|
| `SearchObject` | ค้นหา ABAP Object ผ่าน ADT `quickSearch` | `query` *(บังคับ)*, `object_type`, `max_results` *(ค่าเริ่มต้น `25`)* |
| `GetSource` | อ่าน Source Code ของ Program, Class (หรือ Include: `definitions`, `implementations`, `macros`, `testclasses`), Interface, Function Module, CDS View หรือ BDEF | `object_type` *(บังคับ)*, `name` *(บังคับ)*, `parent` *(สำหรับ `FUNC`)*, `include` *(สำหรับ `CLAS`)* |
| `GetWhereUsed` | ค้นหาการใช้งาน (Where-Used List) ของ ABAP Object | `object_type` *(บังคับ)*, `name` *(บังคับ)*, `parent` |
| `GetPackageContents` | แสดงรายการ Object ทั้งหมดภายใน Package | `package_name` *(บังคับ)*, `max_objects` *(ค่าเริ่มต้น `200`)* |
| `RunSqlQuery` | รัน Open SQL `SELECT` แบบอ่านอย่างเดียวผ่าน ADT Data Preview (`datapreview/freestyle`); ตรวจ `--sql-allowed-tables`/`--sql-blocked-tables` และถูกซ่อนเมื่อใส่ `--disable-sql` | `sql` *(บังคับ)*, `row_number` *(ค่าเริ่มต้น `100`)* |
| `ReadAdtUri` | อ่านข้อมูลจาก `/sap/bc/adt/...` ใดๆ ด้วยเมธอด GET | `uri` *(บังคับ)*, `accept` |
| `SyntaxCheck` | ตรวจ Syntax ของ ABAP (`abapCheckRun`) ทั้งโค้ดที่บันทึกแล้วหรือโค้ดที่ส่งตรวจก่อนบันทึก | `object_type` *(บังคับ)*, `name` *(บังคับ)*, `source`, `parent`, `version` *(ค่าเริ่มต้น `active`)* |
| `GetInactiveObjects` | แสดงรายการ ABAP Object ที่ยังอยู่ในสถานะ Inactive ของผู้ใช้งาน | *(ไม่มี)* |
| `AtcGetCustomizing` | อ่านการตั้งค่า ATC ของระบบ (เช่น Default Check Variant, Exemption Reasons) | *(ไม่มี)* |
| `AtcListVariants` | แสดงรายชื่อ ATC / Code Inspector Variants (จัดอันดับ `Z*`/`Y*` ขึ้นก่อน) | `filter`, `include_veri` *(ค่าเริ่มต้น `false`)* |
| `AtcRunCheck` | รัน ATC บน Object หรือ Package พร้อมแนบโค้ดรอบบรรทัดที่มีปัญหา และคำแนะนำ `#EC`/`##` | `object_name`, `object_type`, `object_uri`, `check_variant`, `max_verdicts` *(ค่าเริ่มต้น `200`)*, `include_exempted` *(ค่าเริ่มต้น `true`)*, `include_code_snippets` *(ค่าเริ่มต้น `true`)*, `include_doc_hints` *(ค่าเริ่มต้น `true`)* |
| `AtcGetWorklist` | ดึงผลลัพธ์ของ ATC Worklist จาก `worklist_id` ที่มีอยู่ | `worklist_id` *(บังคับ)*, `include_exempted`, `include_code_snippets`, `include_doc_hints` |
| `TransportList` | ค้นหารายการ Transport Request จากตาราง `E070`/`E07T` พร้อม fallback ไป ADT CTS API (`/sap/bc/adt/cts/transportrequests` และ `/sap/bc/adt/cts/transports?_action=FIND`) อัตโนมัติ | `user`, `status` (`D`/`R`/`ALL`, ค่าเริ่มต้น `D`), `category` (`K`/`W`/`ALL`, ค่าเริ่มต้น `ALL`), `filter`, `max_results` *(ค่าเริ่มต้น `50`)* |
| `TransportGet` | ดูรายละเอียด Transport Request หรือ Task (Header, Tasks, `E071` Objects, Lock, Inactive warning พร้อม ADT CTS fallback) | `transport_number` *(บังคับ)*, `include_inactive_check` *(ค่าเริ่มต้น `true`)* |
| `AtcRunTransport` | รัน ATC ตรวจ ABAP Code Objects ทั้งหมดที่อยู่ใน Transport Request หรือ Task ก่อน Release | `transport_number` *(บังคับ)*, `check_variant`, `max_verdicts` *(ค่าเริ่มต้น `500`)*, `include_exempted`, `include_code_snippets`, `include_doc_hints` |
| `EnhancementRead` | อ่าน/Dump โค้ดของ `ENHO` (Implicit/Explicit Enhancement) ผ่าน Helper Class (`ZCL_ENH_SOURCE_RUN`) ใน SE24 | `enho_name`, `runner_class`, `max_results` *(ค่าเริ่มต้น `50`)* |

> **⚠️ คำเตือนด้านความเป็นส่วนตัวของข้อมูล (`RunSqlQuery`):** เครื่องมือ `RunSqlQuery` **เปิดใช้งานเป็นค่าเริ่มต้น** (อ่านอย่างเดียวด้วย `SELECT`) ทำให้ AI สามารถอ่านข้อมูลจาก **ทุกตารางใน SAP** ที่ User (`SAP_USERNAME`) มีสิทธิ์เข้าถึงได้ รวมถึงข้อมูลส่วนบุคคล, HR, การเงิน หรือข้อมูลผู้ป่วยในระบบที่มีข้อมูลจริง (เช่น QAS / PRD) แนะนำให้ผู้ใช้งานเลือกปิดด้วย `--disable-sql` หรือจำกัดสิทธิ์ด้วย `--sql-allowed-tables` / `--sql-blocked-tables` ตามความเหมาะสมของแต่ละระบบครับ

### 2. เครื่องมือเขียนและ Activate (2 ตัวหลัก + 1 ตัวเสริม ENHO — ถูกซ่อนและปิดใช้งานเมื่อใส่ `--readonly`)

| ชื่อ Tool | หน้าที่ | พารามิเตอร์ |
|---|---|---|
| `WriteSource` | บันทึก ABAP Source อย่างปลอดภัย (`SafetyPolicy` -> `SyntaxCheck` -> `LOCK` -> `PUT` -> `UNLOCK` อัตโนมัติ -> Activate ตามกำหนด) | `object_type` *(บังคับ)*, `name` *(บังคับ)*, `source` *(บังคับ)*, `package`, `transport`, `activate` *(ค่าเริ่มต้น `true`)*, `parent`, `include` |
| `ActivateObject` | สั่ง Activate ABAP Object ที่ยัง Inactive (ตรวจสอบผ่าน `SafetyPolicy` ก่อนเสมอ) | `object_type` *(บังคับ)*, `name` *(บังคับ)*, `transport`, `parent` |
| `EnhancementUpdate` *(opt-in: `--enable-enho-write`)* | แก้ไขโค้ด `ENHO` Hook Implementation บนเครื่อง DEV ผ่าน `ZCL_ENH_SOURCE_RUN` (ค่าเริ่มต้น `dry_run=true`, ตรวจ SafetyPolicy + บังคับ TR + คืนค่ารหัส class ให้อัตโนมัติเสมอ) | `enho_name` *(บังคับ)*, `full_name` *(บังคับ)*, `source` *(บังคับ)*, `package`, `transport`, `dry_run` *(ค่าเริ่มต้น `true`)*, `activate` *(ค่าเริ่มต้น `true`)*, `runner_class` |

---

## เสริม (Optional): การดูและแก้ Source-Code Enhancement (`ENHO`) ผ่าน `ZCL_ENH_SOURCE_RUN`

โดยปกติ SAP ADT ไม่มี REST endpoint สำหรับแก้ Source Code ของ Implicit/Explicit `ENHO` โดยตรง โปรเจกต์นี้จึงเตรียมไฟล์ ABAP ต้นแบบ [`abap/ZCL_ENH_SOURCE_RUN.abap`](abap/ZCL_ENH_SOURCE_RUN.abap) ไว้ให้ใช้คู่กับ `EnhancementRead` และ `EnhancementUpdate`

### ขั้นตอนเตรียม Class ที่ SE24 เอง (จำเป็นต้องทำก่อนใช้ฟังก์ชันนี้)

> **สำคัญ:** MCP **ไม่ได้สร้าง Class `ZCL_ENH_SOURCE_RUN` บน SAP ให้อัตโนมัติ** ถ้ายังไม่ได้สร้าง Class นี้ Tool อื่นๆ อีก 15 ตัว (`SearchObject`, `GetSource`, `AtcRunCheck`, `WriteSource` ฯลฯ) ยังทำงานได้ตามปกติ ยกเว้น `EnhancementRead` และ `EnhancementUpdate`

1. เปิด Transaction **`SE24`** บนเครื่อง **DEV**
2. สร้าง Class ชื่อ **`ZCL_ENH_SOURCE_RUN`** (`Public`, `Final`) และบันทึกไว้ใน Package **`$TMP` (Local Object) เท่านั้น — ห้ามผูก Transport และห้ามส่งขึ้น QAS/PRD เด็ดขาด**
3. กดสลับเป็นโหมด **Source Code-Based** แล้ววางโค้ดทั้งหมดจากไฟล์ [`abap/ZCL_ENH_SOURCE_RUN.abap`](abap/ZCL_ENH_SOURCE_RUN.abap)
4. กด **Save** และ **Activate (`Ctrl+F3`)**
5. ทดสอบเรียก `EnhancementRead` (อ่านอย่างเดียว) เพื่อยืนยันว่าเชื่อมต่อสำเร็จ

### ข้อควรระวังสำคัญมากก่อนเปิดใช้งาน (`--enable-enho-write`)

- **ใช้บนเครื่อง DEV เท่านั้น:** ห้ามใส่ `--enable-enho-write` และห้ามนำ `ZCL_ENH_SOURCE_RUN` ขึ้น QAS หรือ PRD โดยเด็ดขาด
- **ความเสี่ยงต่อโปรแกรม Standard ของ SAP:** โค้ดใน `ENHO` ถูกแทรกเข้าไปทำงานใน Transaction/โปรแกรมมาตรฐานของ SAP หากแก้โค้ดผิด syntax หรือเกิด runtime error อาจทำให้ SAP Standard **Short Dump** ทันที จึงควร:
  1. รันด้วย **`dry_run: true`** (ค่าเริ่มต้น) ทุกครั้งเพื่อตรวจ `ENHO`, `EXTID`, `POSITION` และจำนวนบรรทัดก่อนเขียนจริง
  2. ทดสอบรัน Transaction จริงใน SAP GUI และรัน `AtcRunCheck` / Syntax Check หลังแก้ไขทุกครั้ง
- **บังคับอยู่แค่ใน `$TMP`:** ตัว MCP จะบล็อกทันทีหากพบว่า `ZCL_ENH_SOURCE_RUN` อยู่ใน Package อื่นที่ไม่ใช่ `$*` เพื่อป้องกันโค้ดชั่วคราวหลุดเข้า Transport Request
- **ห้ามรัน `EnhancementUpdate` ชนกันหลายคนพร้อมกัน:** เนื่องจาก MCP แก้โค้ดใน `ZCL_ENH_SOURCE_RUN` ชั่วคราวระหว่าง marker `*>>MCP_DISPATCH_START` ... `*<<MCP_DISPATCH_END` หากมีนักพัฒนาหลายคนใช้พร้อมกันบนเครื่อง DEV เดียวกัน แนะนำให้ตั้งชื่อแยกต่อคนด้วย `--enho-runner-class=ZCL_ENH_SOURCE_RUN_DEV1`
- **การคืนค่าอัตโนมัติ (Guaranteed Restore):** หลังรัน `EnhancementUpdate` เสร็จ (หรือแม้เกิด error ระหว่างรัน) MCP จะคืนค่า `ZCL_ENH_SOURCE_RUN` กลับเป็นโหมดอ่าน `dump_all( out ).` ให้ทันที แต่หากเน็ตตัดขาดกลางคัน ให้เข้าไปรีเซ็ตช่วง `*>>MCP_DISPATCH_START` ใน `SE24` ด้วยตนเอง
- **แนวทาง Clean Core ที่แนะนำ:** สำหรับงานพัฒนาใหม่ แนะนำให้สร้าง `ENHO` ใน SAP GUI แค่ 1–2 บรรทัดเรียกไปยัง **`ZCL_...`** แล้วเขียน Logic ทั้งหมดใน Class ปกติ เพื่อให้ AI แก้ไขผ่าน `WriteSource` ได้อย่างปลอดภัยที่สุดครับ

---

## ตัวอย่างการตั้งค่าใน AI Client

สามารถนำ Binary ตัวเดียวไปใช้เชื่อมต่อหลายระบบ SAP พร้อมกันได้ เช่น เครื่อง DEV แบบ RFC ที่อนุญาตแก้ไขเฉพาะ `Z*,Y*,$TMP` และเครื่อง QAS แบบ `--readonly`

### Claude Desktop (`claude_desktop_config.json`)

```json
{
  "mcpServers": {
    "abap-dev": {
      "command": "C:\\Tools\\sap-abap-mcp\\sap-abap-mcp.exe",
      "args": [
        "--env-path=C:\\secrets\\sap-dev.env",
        "--connection-type=rfc",
        "--sysnr=00",
        "--write-packages=Z*,Y*,$TMP",
        "--require-transport=true"
      ]
    },
    "abap-qas": {
      "command": "C:\\Tools\\sap-abap-mcp\\sap-abap-mcp.exe",
      "args": [
        "--env-path=C:\\secrets\\sap-qas.env",
        "--connection-type=rfc",
        "--readonly",
        "--disable-sql"
      ]
    }
  }
}
```

*(บน Linux/macOS ให้เปลี่ยน `"command"` และ `--env-path` เป็น path แบบ Unix เช่น `/usr/local/bin/sap-abap-mcp`)*

### Claude Code (`claude mcp add` หรือ `.mcp.json`)

```bash
# เครื่อง DEV (โหมด RFC พร้อมบังคับระบุ Transport สำหรับ Package จริง)
claude mcp add abap-dev -- /path/to/sap-abap-mcp \
  --env-path=/path/to/secrets/sap-dev.env \
  --connection-type=rfc \
  --write-packages=Z*,Y*,$TMP \
  --require-transport=true

# เครื่อง QAS (โหมด HTTP อ่านอย่างเดียว ปลอดภัยสูงสุด)
claude mcp add abap-qas -- /path/to/sap-abap-mcp \
  --env-path=/path/to/secrets/sap-qas.env \
  --connection-type=http \
  --readonly
```

---

## ตัวอย่างคำสั่ง (Prompts) และ Workflow การใช้งาน

ตัวอย่าง Prompt ที่ใช้สั่ง AI ได้ทันที:

- *"ช่วยค้นหาโปรแกรมที่ชื่อขึ้นต้นด้วย `ZMY_` แล้วอ่านซอร์สโค้ดของ `ZMY_PROGRAM` ให้หน่อย"*
- *"รัน `AtcRunCheck` กับ `ZMY_PROGRAM` แสดงรายการ Priority 1 และ 2 พร้อมแนวทางแก้ไขและ suppress hint"*
- *"ตรวจ Transport `DEVK900001` ด้วย `TransportGet` ว่ามี object ไหนยังไม่ Active แล้วช่วยรัน `AtcRunTransport` ก่อน Release"*
- *"รัน SQL ตรวจดูข้อมูล 20 แถวแรกจากตาราง `T000` ด้วย `RunSqlQuery`"*

### แนวทางการทำงานแนะนำ

1. **อ่านและวิเคราะห์โค้ด (`--readonly`):** `SearchObject` -> `GetPackageContents` -> `GetSource` / `GetWhereUsed` / `RunSqlQuery`
2. **ตรวจและแก้ ATC ครบวงจร:** `AtcGetCustomizing` / `AtcListVariants` -> `AtcRunCheck` (ได้เลขบรรทัด + โค้ดแวดล้อม + คำแนะนำ `#EC`/`##`) -> แก้โค้ดและตรวจด้วย `SyntaxCheck` / `WriteSource` -> รัน `AtcRunCheck` ยืนยันผล
3. **Gate ตรวจก่อนปล่อย Transport:** `TransportList` -> `TransportGet` (เช็ก Task, รายการ Object, Lock และ Inactive) -> `AtcRunTransport`

---

## การแก้ปัญหาที่พบบ่อย (Troubleshooting)

- **เกิด HTTP 423 (`Resource locked`) ตอนรัน Syntax Check / Lock / Write ผ่าน HTTP:**
  เครื่อง SAP บางระบบ (โดยเฉพาะ ECC หรือระบบที่ผ่าน Reverse Proxy) ไม่คง Session Cookie ระหว่างคำขอ HTTP ADT ทำให้ Lock หลุด แนะนำให้เปลี่ยนมาใช้ `--connection-type=rfc` (`--sysnr=XX`) ซึ่งคง stateful RFC session ได้เสถียรกว่า
- **โหมด RFC แจ้งว่าไม่พบ `sapnwrfc.dll` / `libsapnwrfc.so`:**
  ตรวจสอบว่าได้ติดตั้ง SAP NW RFC SDK แบบ 64-bit แล้ว และใส่โฟลเดอร์ `lib` (ที่มีทั้ง `sapnwrfc` และไฟล์ `icu*`) ไว้ใน `PATH` / `LD_LIBRARY_PATH` / `DYLD_LIBRARY_PATH` หรือกำหนด `SAPNWRFC_HOME`
- **เครื่อง DEV ใช้ HTTPS Self-Signed Certificate แล้วเชื่อมต่อไม่ผ่าน:**
  เพิ่ม Flag `--insecure` เมื่อใช้งานโหมด `--connection-type=http`
- **System Number (`--sysnr`) สำหรับ RFC ไม่ตรง:**
  หาก URL ใช้พอร์ตมาตรฐาน เช่น `:8000` หรือ `:8081` ระบบจะเดาเป็น `00` หรือ `81` ให้อัตโนมัติ แต่หากผ่าน Load Balancer หรือพอร์ตอื่น ให้ระบุ `--sysnr=XX` (หรือ `SAP_SYSNR=XX` ใน `.env`) ให้ชัดเจน

---

## การพัฒนาและทดสอบ (Development & Testing)

Unit test และ Integration test ทั้งหมดรันแบบออฟไลน์ได้โดยไม่ต้องเชื่อมต่อเครื่อง SAP หรือมีไฟล์ SAP NW RFC SDK:

```bash
# ตรวจสอบ Format
cargo fmt --all -- --check

# ตรวจ Lint ด้วย Clippy (ห้ามมี warning)
cargo clippy --all-targets -- -D warnings

# รัน Test ทั้งหมด
cargo test
```

ดูรายละเอียดเพิ่มเติมได้ที่ [CONTRIBUTING.md](CONTRIBUTING.md) และ [SECURITY.md](SECURITY.md)
