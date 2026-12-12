package com.glossgraph.android

import android.os.Bundle
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import androidx.activity.viewModels
import com.glossgraph.android.ui.GlossGraphApp
import com.glossgraph.android.ui.theme.GlossGraphTheme

class MainActivity : ComponentActivity() {
    private val viewModel: GlossViewModel by viewModels()

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        enableEdgeToEdge()
        setContent {
            GlossGraphTheme {
                GlossGraphApp(viewModel = viewModel)
            }
        }
    }
}
