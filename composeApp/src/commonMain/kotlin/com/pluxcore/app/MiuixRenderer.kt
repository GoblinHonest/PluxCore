package com.pluxcore.app

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.text.input.rememberTextFieldState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.snapshotFlow
import androidx.compose.ui.Modifier
import androidx.compose.ui.unit.dp
import top.yukonga.miuix.kmp.basic.Button
import top.yukonga.miuix.kmp.basic.Text
import top.yukonga.miuix.kmp.basic.TextField

/**
 * The miuix renderer plugin: draws [UiNode] declarations in HyperOS
 * style. Swap this file for another renderer and every business
 * plugin keeps working unchanged.
 */
object MiuixRenderer : Renderer {
    override val name: String = "miuix"
}

@Composable
fun RenderUiNode(
    pluginId: String,
    node: UiNode,
    onEvent: (UiEvent) -> Unit,
    modifier: Modifier = Modifier,
) {
    when (node) {
        is UiNode.Column -> Column(
            modifier = modifier.padding(16.dp),
            verticalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            node.children.forEach { RenderUiNode(pluginId, it, onEvent) }
        }

        is UiNode.Row -> Row(
            modifier = modifier,
            horizontalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            node.children.forEach { RenderUiNode(pluginId, it, onEvent) }
        }

        is UiNode.Text -> Text(text = node.content, modifier = modifier)

        is UiNode.Button -> Button(
            onClick = { onEvent(UiEvent.Action(pluginId, node.action)) },
            modifier = modifier,
        ) {
            Text(node.label)
        }

        is UiNode.Input -> {
            val state = rememberTextFieldState()
            LaunchedEffect(state) {
                snapshotFlow { state.text.toString() }.collect { value ->
                    onEvent(UiEvent.InputChanged(pluginId, node.field, value))
                }
            }
            TextField(
                state = state,
                label = node.placeholder,
                modifier = modifier.fillMaxWidth(),
            )
        }

        is UiNode.UiList -> LazyColumn(
            modifier = modifier,
            verticalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            items(node.items) { item -> RenderUiNode(pluginId, item, onEvent) }
        }

        // Unknown custom components are skipped, never fatal.
        is UiNode.Custom -> Unit
    }
}
