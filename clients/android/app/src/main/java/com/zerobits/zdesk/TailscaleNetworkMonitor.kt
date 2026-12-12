package com.zerobits.zdesk

import android.net.ConnectivityManager
import android.net.LinkProperties
import android.net.Network
import android.os.Handler
import android.os.Looper

internal class TailscaleNetworkMonitor(private val connectivity: ConnectivityManager) : AutoCloseable {
    private var network: Network? = null
    private var interfaceName = ""
    private val callback = object : ConnectivityManager.NetworkCallback() {
        override fun onAvailable(network: Network) {
            if (this@TailscaleNetworkMonitor.network != network) {
                this@TailscaleNetworkMonitor.network = network
                update("")
            }
        }

        override fun onLinkPropertiesChanged(network: Network, properties: LinkProperties) {
            if (this@TailscaleNetworkMonitor.network == network) {
                update(properties.interfaceName.orEmpty())
            }
        }

        override fun onLost(network: Network) {
            if (this@TailscaleNetworkMonitor.network == network) {
                this@TailscaleNetworkMonitor.network = null
                update("")
            }
        }
    }

    init {
        connectivity.registerDefaultNetworkCallback(callback, Handler(Looper.getMainLooper()))
    }

    private fun update(next: String) {
        if (next != interfaceName) {
            interfaceName = next
            NativeCore.updateTailscaleNetwork(next)
        }
    }

    override fun close() {
        connectivity.unregisterNetworkCallback(callback)
    }
}
