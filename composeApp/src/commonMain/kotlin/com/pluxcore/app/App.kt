package com.pluxcore.app

import androidx.compose.foundation.layout.padding
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import top.yukonga.miuix.kmp.basic.Scaffold
import top.yukonga.miuix.kmp.basic.TopAppBar
import top.yukonga.miuix.kmp.theme.ColorSchemeMode
import top.yukonga.miuix.kmp.theme.MiuixTheme
import top.yukonga.miuix.kmp.theme.ThemeController

/**
 * Client host shell. The screen below is not hard-coded UI: it is a
 * [UiNode] declaration (as a business plugin would emit) drawn by the
 * miuix renderer plugin. Swap the renderer, keep the declaration.
 */
@Composable
fun App() {
    val controller = remember { ThemeController(ColorSchemeMode.System) }
    var lastEvent by remember { mutableStateOf("no event yet") }

    val declaredUi = UiNode.Column(
        children = listOf(
            UiNode.Text("Everything is a plugin, including the UI, everywhere."),
            UiNode.Text("This screen is a declaration rendered by the miuix plugin."),
            UiNode.Input(field = "name", placeholder = "Your name"),
            UiNode.Button(label = "Say hello", action = "hello"),
            UiNode.Text("Last event: $lastEvent"),
        ),
    )

    MiuixTheme(controller = controller) {
        Scaffold(
            topBar = { TopAppBar(title = "PluxCore") },
        ) { padding ->
            RenderUiNode(
                pluginId = "pluxcore.demo",
                node = declaredUi,
                onEvent = { event -> lastEvent = event.toString() },
                modifier = Modifier.padding(padding),
            )
        }
    }
}
