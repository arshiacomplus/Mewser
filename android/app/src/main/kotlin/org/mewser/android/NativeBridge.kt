package org.mewser.android

object NativeBridge {
    init {
        System.loadLibrary("mewser_android")
    }

    external fun startDaemon(
        bindAddr: String,
        configPath: String,
        masterdnsPath: String?
    ): String

    external fun stopDaemon()

    external fun getAuthUrl(): String?

    external fun mintAuthUrl(): String?
}
