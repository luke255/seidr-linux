package android.net.nsd

import java.net.InetAddress

/** What Seiðr puts in an mDNS advert and reads from one. Nothing here goes near a network. */
class NsdServiceInfo {
    var serviceName: String? = null
    var serviceType: String? = null
    var port = 0
    var host: InetAddress? = null
    val attributes: MutableMap<String, ByteArray?> = linkedMapOf()
    fun setAttribute(k: String, v: String) { attributes[k] = v.toByteArray() }
}

/** Keeps what it's given to advertise, and advertises nothing. */
class NsdManager {
    interface RegistrationListener {
        fun onServiceRegistered(info: NsdServiceInfo)
        fun onRegistrationFailed(info: NsdServiceInfo, error: Int)
        fun onServiceUnregistered(info: NsdServiceInfo)
        fun onUnregistrationFailed(info: NsdServiceInfo, error: Int)
    }
    var given: NsdServiceInfo? = null
    fun registerService(info: NsdServiceInfo, @Suppress("UNUSED_PARAMETER") protocol: Int, @Suppress("UNUSED_PARAMETER") l: RegistrationListener) { given = info }
    fun unregisterService(@Suppress("UNUSED_PARAMETER") l: RegistrationListener) {}
}
