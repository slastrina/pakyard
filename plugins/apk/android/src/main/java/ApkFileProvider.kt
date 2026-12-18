package com.iokig.pakyard.apk

import androidx.core.content.FileProvider

// Its own class so the manifest merger doesn't clash with the app's FileProvider.
class ApkFileProvider : FileProvider()
