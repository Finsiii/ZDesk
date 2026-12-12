package com.zerobits.zdesk

import android.net.ConnectivityManager
import android.net.LinkProperties
import android.net.Network
import android.net.NetworkCapabilities
import android.os.Handler
import android.os.Looper

internal class TailscaleNetworkMonitor(
    private val connectivity: ConnectivityManager,
    private val embedded: Boolean,
    private val onAvailability: (Boolean, Boolean?) -> Unit,
) : AutoCloseable {
    private var network: Network? = connectivity.activeNetwork
    private var link: LinkProperties? = network?.let(connectivity::getLinkProperties)
    private var validated: Boolean? = network?.let(connectivity::getNetworkCapabilities)
        ?.hasCapability(NetworkCapabilities.NET_CAPABILITY_VALIDATED)
    private val callback = object : ConnectivityManager.NetworkCallback() {
        override fun onAvailable(network: Network) {
            if (this@TailscaleNetworkMonitor.network != network) {
                this@TailscaleNetworkMonitor.network = network
                link = null
                validated = null
                publishAvailability()
            }
        }

        override fun onLinkPropertiesChanged(network: Network, properties: LinkProperties) {
            if (this@TailscaleNetworkMonitor.network == network && link != properties) {
                link = properties
                updateRoute(properties.interfaceName.orEmpty())
            }
        }

        override fun onCapabilitiesChanged(network: Network, capabilities: NetworkCapabilities) {
            if (this@TailscaleNetworkMonitor.network == network) {
                validated = capabilities.hasCapability(NetworkCapabilities.NET_CAPABILITY_VALIDATED)
                publishAvailability()
            }
        }

        override fun onLost(network: Network) {
            if (this@TailscaleNetworkMonitor.network == network) {
                this@TailscaleNetworkMonitor.network = null
                link = null
                validated = null
                updateRoute("")
                publishAvailability()
            }
        }
    }

    init {
        publishAvailability()
        updateRoute(link?.interfaceName.orEmpty())
        connectivity.registerDefaultNetworkCallback(callback, Handler(Looper.getMainLooper()))
    }

    private fun publishAvailability() {
        NativeCore.setNetworkAvailable(network != null)
        onAvailability(network != null, validated)
    }

    private fun updateRoute(interfaceName: String) {
        if (embedded) NativeCore.updateTailscaleNetwork(interfaceName)
    }

    override fun close() {
        connectivity.unregisterNetworkCallback(callback)
    }
}
