package com.pluxcore.app

/**
 * UI declaration protocol — Kotlin mirror of
 * `pluxcore-abstractions::ui::UiNode`.
 *
 * Business plugins declare UI structure; a renderer plugin draws it.
 * miuix is the default renderer and can be swapped or omitted.
 */
sealed interface UiNode {
    data class Column(val children: List<UiNode>) : UiNode
    data class Row(val children: List<UiNode>) : UiNode
    data class Text(val content: String) : UiNode
    data class Button(val label: String, val action: String) : UiNode
    data class Input(val field: String, val placeholder: String) : UiNode
    data class UiList(val items: List<UiNode>) : UiNode

    /** Escape hatch: unknown components are skipped, never fatal. */
    data class Custom(val component: String, val props: String) : UiNode
}

/** Events flowing back from the renderer to the declaring plugin. */
sealed interface UiEvent {
    data class Action(val pluginId: String, val action: String) : UiEvent
    data class InputChanged(val pluginId: String, val field: String, val value: String) : UiEvent
}

/**
 * A renderer plugin: turns declared UI into something visible.
 * Implemented by miuix (default), Material, iOS style, Web, or a
 * headless API renderer on the server.
 */
interface Renderer {
    val name: String
}
