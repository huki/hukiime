package com.hukiime.ime

import android.app.Activity
import android.content.Intent
import android.net.Uri
import android.os.Bundle
import android.provider.OpenableColumns
import android.view.Gravity
import android.widget.Button
import android.widget.LinearLayout
import android.widget.TextView
import java.io.File

class SetupActivity : Activity() {

    private val REQUEST_PICK_CIN = 1
    private val REQUEST_PICK_TOML = 2

    private lateinit var cinStatus: TextView
    private lateinit var tomlStatus: TextView

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)

        val layout = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            gravity = Gravity.CENTER
            setPadding(64, 64, 64, 64)
        }

        layout.addView(TextView(this).apply {
            text = "Hukiime IME 設定"
            textSize = 22f
            gravity = Gravity.CENTER
            setPadding(0, 0, 0, 48)
        })

        // .cin section
        layout.addView(sectionLabel(".cin 輸入法表格（必要）"))
        cinStatus = statusView(File(filesDir, "input.cin"))
        layout.addView(cinStatus)
        layout.addView(Button(this).apply {
            text = "選擇 .cin 檔案"
            setOnClickListener { pickFile(REQUEST_PICK_CIN) }
        })

        layout.addView(spacer(48))

        // .toml section
        layout.addView(sectionLabel(".toml 行為設定（選擇性，不匯入使用內建預設值）"))
        tomlStatus = statusView(File(filesDir, "input.toml"))
        layout.addView(tomlStatus)
        layout.addView(Button(this).apply {
            text = "選擇 .toml 檔案"
            setOnClickListener { pickFile(REQUEST_PICK_TOML) }
        })

        setContentView(layout)
    }

    private fun sectionLabel(text: String) = TextView(this).apply {
        this.text = text
        textSize = 15f
        setPadding(0, 0, 0, 8)
    }

    private fun statusView(file: File) = TextView(this).apply {
        textSize = 13f
        setTextColor(0xFF607D8B.toInt())
        text = if (file.exists()) "已載入：${file.name}" else "尚未匯入"
        setPadding(0, 0, 0, 4)
    }

    private fun spacer(dp: Int) = android.view.View(this).apply {
        layoutParams = LinearLayout.LayoutParams(
            LinearLayout.LayoutParams.MATCH_PARENT, dp
        )
    }

    private fun pickFile(requestCode: Int) {
        val intent = Intent(Intent.ACTION_OPEN_DOCUMENT).apply {
            addCategory(Intent.CATEGORY_OPENABLE)
            type = "*/*"
        }
        startActivityForResult(intent, requestCode)
    }

    override fun onActivityResult(requestCode: Int, resultCode: Int, data: Intent?) {
        if (resultCode != RESULT_OK) return
        val uri = data?.data ?: return
        when (requestCode) {
            REQUEST_PICK_CIN -> importFile(uri, "input.cin", cinStatus)
            REQUEST_PICK_TOML -> importFile(uri, "input.toml", tomlStatus)
        }
    }

    private fun importFile(uri: Uri, destName: String, status: TextView) {
        try {
            val input = contentResolver.openInputStream(uri) ?: return
            File(filesDir, destName).outputStream().use { out -> input.copyTo(out) }
            input.close()
            val displayName = queryFileName(uri) ?: destName
            status.text = "已匯入：$displayName"
        } catch (e: Exception) {
            status.text = "匯入失敗：${e.message}"
        }
    }

    private fun queryFileName(uri: Uri): String? =
        contentResolver.query(uri, null, null, null, null)?.use { cursor ->
            val idx = cursor.getColumnIndex(OpenableColumns.DISPLAY_NAME)
            cursor.moveToFirst()
            if (idx >= 0) cursor.getString(idx) else null
        }
}
