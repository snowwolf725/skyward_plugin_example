# Skyward 計算器外掛

一個給 Skyward Recovery 用的觸控計算器外掛，支援加、減、乘、除。
它依照 [skyward_plugin_example](https://github.com/snowwolf725/skyward_plugin_example)
的結構撰寫，對照 [skyward](https://github.com/snowwolf725/skyward) 的
`feat-plugin` 分支（ABI v1）：主程式用 `dlopen` 載入 `runtime.so`，呼叫
`skyward_plugin_entry()` 取得 `PluginExports` 表，外掛再透過 `HostApi`
回呼繪圖（`fill_rect` / `fill_round_rect` / `text` / `text_width`）並接收
觸控事件。外掛不開檔案、不連網路，`plugin.json` 只宣告 `display` 與
`touch-input` 權限。

新版 ABI 仍在 `HostApi` 尾端追加了不透明句柄式檔案回呼
（`file_open` / `file_read` / `file_write` / `file_seek` / `file_close` /
`file_remove`）及對應旗標與錯誤碼；因為是追加在尾端，版本維持 v1，舊外掛
不重新編譯也能載入。本計算器示範未使用這些檔案回呼，`src/abi.rs` 的單元測試
會檢查尾端欄位與結構大小，避免日後同步時誤改排列。

![計算器預覽](preview.png)

（預覽圖是依相同版面與配色繪製的示意圖，不是實機截圖。）

## 功能

- 加 `+`、減 `−`、乘 `×`、除 `÷`，可連續運算（`2 + 3 + 4 =`）
- 小數點、百分比 `%`、正負號 `±`、退格 `←`、清除 `C`
- 顯示目前算式（例如 `12 + 7 =`）與千分位分隔的結果
- 連按 `=` 重複上一個運算；按錯運算子可直接改按另一個
- 除以零或結果溢位時顯示「錯誤」，按數字或 `C` 重新開始
- 版面依主程式給的矩形大小縮放，繪圖與觸控命中用同一份版面計算
- 按 Back 交還主程式離開外掛（`key()` 回傳 0）

運算遵循先乘除、後加減的優先順序，同級運算由左至右：
`2 + 3 × 4 =` 的結果是 14，`20 ÷ 5 ÷ 2 =` 是 2。整個算式會保留到按
`=` 才求值，並即時顯示在顯示器上方的小字行。

## 安裝

把安裝包解壓到手機的 `/sdcard/skyward/plugins/calculator/`，裡面要有
`plugin.json` 與 `runtime.so` 兩個檔案，然後在 Skyward 的外掛頁面開啟
「計算器」。手動放置時也可以直接複製這兩個檔案到該資料夾。

## 建置

需要 Rust（edition 2024）、`cargo-ndk` 與 Android NDK：

```sh
./build.sh
```

這會編譯 arm64-v8a（platform 30）的 `runtime.so`，並把 `resources/`
（含 `plugin.json`）一起打包成
`target/plugin/skyward-plugin-calculator-0.1.1.zip`。
加 `--out <path>` 可指定輸出位置。

## 結構

| 檔案 | 說明 |
| --- | --- |
| `src/lib.rs` | 外掛入口、版面、繪圖與觸控處理 |
| `src/calc.rs` | 計算機狀態機（不含繪圖，可在 host 上單元測試） |
| `src/abi.rs` | 自主程式 `skyward-plugin/src/abi.rs` 複製的 ABI v1 定義（含尾端檔案、目錄、位圖與語系回呼），須與主程式同步 |
| `src/bin/pack.rs` | 把 `resources/` 與編好的 `.so` 打成安裝包 |
| `resources/plugin.json` | 外掛清單（id、名稱、權限、多語系） |

## 測試

```sh
cargo test
```

涵蓋四則運算、先乘除後加減、同級左結合、重複 `=`、除以零、編輯鍵、千分位與版面不重疊。
