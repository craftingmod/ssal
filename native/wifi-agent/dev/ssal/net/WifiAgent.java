package dev.ssal.net;

import android.content.Context;
import android.net.ConnectivityManager;
import android.net.IpPrefix;
import android.net.LinkAddress;
import android.net.LinkProperties;
import android.net.Network;
import android.net.NetworkAgent;
import android.net.NetworkAgentConfig;
import android.net.NetworkCapabilities;
import android.net.NetworkProvider;
import android.net.NetworkScore;
import android.net.RouteInfo;
import android.net.TransportInfo;
import android.os.Handler;
import android.os.IBinder;
import android.os.Looper;

import java.lang.reflect.Constructor;
import java.lang.reflect.Method;
import java.net.InetAddress;
import java.nio.charset.StandardCharsets;
import java.util.Arrays;

/**
 * Registers the Guest virtual network interface (default: eth0) with ConnectivityService
 * as a TRANSPORT_WIFI NetworkAgent so apps see an unmetered Wi-Fi connection.
 */
public final class WifiAgent {
    private static final String TAG = "SsalWifiAgent";
    private static final int MAX_REGISTER_ATTEMPTS = 60;

    private static final class SsalWifiNetworkAgent extends NetworkAgent {
        private final Handler handler;
        private final NetworkCapabilities capabilities;
        private final LinkProperties linkProperties;
        private final NetworkScore score;

        SsalWifiNetworkAgent(
                Context context,
                Looper looper,
                NetworkCapabilities nc,
                LinkProperties lp,
                NetworkScore score,
                NetworkAgentConfig config,
                NetworkProvider provider) {
            super(context, looper, TAG, nc, lp, score, config, provider);
            this.handler = new Handler(looper);
            this.capabilities = nc;
            this.linkProperties = lp;
            this.score = score;
        }

        @Override
        public void onNetworkUnwanted() {
            System.out.println("GUEST_WIFI_AGENT_UNWANTED");
            System.out.flush();
            handler.postDelayed(new Runnable() {
                @Override
                public void run() {
                    try {
                        Network net = register();
                        sendNetworkCapabilities(capabilities);
                        sendLinkProperties(linkProperties);
                        sendNetworkScore(score);
                        markConnected();
                        System.out.println("GUEST_WIFI_AGENT_REREGISTERED net=" + net);
                        System.out.flush();
                    } catch (Throwable t) {
                        System.err.println("GUEST_WIFI_AGENT_REREGISTER_ERR=" + t);
                        System.err.flush();
                    }
                }
            }, 1000L);
        }
    }

    private static Object buildWifiInfo() {
        try {
            Class<?> builderCls = Class.forName("android.net.wifi.WifiInfo$Builder");
            Object builder = builderCls.getConstructor().newInstance();
            try {
                builderCls.getMethod("setSsid", byte[].class)
                        .invoke(builder, "SSAL-WiFi".getBytes(StandardCharsets.UTF_8));
            } catch (Throwable ignored) {
            }
            try {
                builderCls.getMethod("setBssid", String.class)
                        .invoke(builder, "02:00:00:00:00:01");
            } catch (Throwable ignored) {
            }
            try {
                builderCls.getMethod("setRssi", int.class).invoke(builder, -50);
            } catch (Throwable ignored) {
            }
            try {
                builderCls.getMethod("setCurrentSecurityType", int.class).invoke(builder, 2);
            } catch (Throwable ignored) {
            }
            return builderCls.getMethod("build").invoke(builder);
        } catch (Throwable t) {
            System.err.println("GUEST_WIFI_AGENT_WIFIINFO_WARN=" + t);
            return null;
        }
    }

    private static NetworkCapabilities buildCapabilities() throws Exception {
        Class<?> builderCls = Class.forName("android.net.NetworkCapabilities$Builder");
        Object builder = builderCls.getConstructor().newInstance();
        Method addTransport = builderCls.getMethod("addTransportType", int.class);
        Method addCap = builderCls.getMethod("addCapability", int.class);

        addTransport.invoke(builder, NetworkCapabilities.TRANSPORT_WIFI);

        int[] caps = new int[] {
                NetworkCapabilities.NET_CAPABILITY_INTERNET,
                NetworkCapabilities.NET_CAPABILITY_NOT_METERED,
                NetworkCapabilities.NET_CAPABILITY_NOT_RESTRICTED,
                NetworkCapabilities.NET_CAPABILITY_TRUSTED,
                NetworkCapabilities.NET_CAPABILITY_NOT_VPN,
                NetworkCapabilities.NET_CAPABILITY_NOT_ROAMING,
                NetworkCapabilities.NET_CAPABILITY_NOT_CONGESTED,
                NetworkCapabilities.NET_CAPABILITY_NOT_SUSPENDED,
        };
        for (int cap : caps) {
            addCap.invoke(builder, cap);
        }

        builderCls.getMethod("setLinkUpstreamBandwidthKbps", int.class).invoke(builder, 100_000);
        builderCls.getMethod("setLinkDownstreamBandwidthKbps", int.class).invoke(builder, 100_000);

        try {
            builderCls.getMethod("setSignalStrength", int.class).invoke(builder, -50);
        } catch (Throwable ignored) {
        }

        Object wifiInfo = buildWifiInfo();
        if (wifiInfo != null) {
            try {
                builderCls.getMethod("setTransportInfo", TransportInfo.class).invoke(builder, wifiInfo);
            } catch (Throwable t) {
                System.err.println("GUEST_WIFI_AGENT_TRANSPORTINFO_WARN=" + t);
            }
        }

        return (NetworkCapabilities) builderCls.getMethod("build").invoke(builder);
    }

    private static LinkProperties buildLinkProperties(
            String iface, String ip, int prefixLen, String gateway) throws Exception {
        LinkProperties lp = new LinkProperties();
        lp.setInterfaceName(iface);

        InetAddress ipAddr = InetAddress.getByName(ip);
        Constructor<LinkAddress> linkAddrCtor =
                LinkAddress.class.getConstructor(InetAddress.class, int.class);
        LinkAddress linkAddr = linkAddrCtor.newInstance(ipAddr, prefixLen);
        LinkProperties.class.getMethod("addLinkAddress", LinkAddress.class).invoke(lp, linkAddr);

        InetAddress gwAddr = InetAddress.getByName(gateway);
        byte[] netBytes = ipAddr.getAddress();
        if (netBytes.length == 4 && prefixLen == 24) {
            netBytes[3] = 0;
        }
        InetAddress netAddr = InetAddress.getByAddress(netBytes);

        Constructor<IpPrefix> prefixCtor =
                IpPrefix.class.getConstructor(InetAddress.class, int.class);
        IpPrefix subnetPrefix = prefixCtor.newInstance(netAddr, prefixLen);

        Constructor<RouteInfo> routeCtor =
                RouteInfo.class.getConstructor(IpPrefix.class, InetAddress.class, String.class);
        lp.addRoute(routeCtor.newInstance(subnetPrefix, null, iface));
        lp.addRoute(routeCtor.newInstance(null, gwAddr, iface));

        lp.setDnsServers(Arrays.asList(
                InetAddress.getByName("8.8.8.8"),
                InetAddress.getByName("1.1.1.1")));
        lp.setMtu(1500);
        return lp;
    }

    public static void main(String[] args) throws Exception {
        String iface = args.length > 0 ? args[0] : "eth0";
        String ip = args.length > 1 ? args[1] : "10.242.0.2";
        int prefixLen = args.length > 2 ? Integer.parseInt(args[2]) : 24;
        String gateway = args.length > 3 ? args[3] : "10.242.0.1";

        Looper.prepareMainLooper();

        Method getService = Class.forName("android.os.ServiceManager")
                .getMethod("getService", String.class);
        while (true) {
            IBinder binder = (IBinder) getService.invoke(null, "connectivity");
            if (binder != null) {
                break;
            }
            Thread.sleep(200L);
        }

        Class<?> atCls = Class.forName("android.app.ActivityThread");
        Object at = atCls.getMethod("systemMain").invoke(null);
        Context context = (Context) atCls.getMethod("getSystemContext").invoke(at);

        ConnectivityManager cm =
                (ConnectivityManager) context.getSystemService(Context.CONNECTIVITY_SERVICE);
        if (cm == null) {
            throw new IllegalStateException("ConnectivityManager is null");
        }

        NetworkProvider provider =
                new NetworkProvider(context, Looper.getMainLooper(), "SsalWifiProvider");
        try {
            cm.getClass().getMethod("registerNetworkProvider", NetworkProvider.class)
                    .invoke(cm, provider);
        } catch (Throwable t) {
            System.err.println("GUEST_WIFI_AGENT_PROVIDER_WARN=" + t);
        }

        NetworkCapabilities nc = buildCapabilities();
        LinkProperties lp = buildLinkProperties(iface, ip, prefixLen, gateway);
        NetworkScore score = new NetworkScore.Builder()
                .setLegacyInt(60)
                .setTransportPrimary(true)
                .build();
        NetworkAgentConfig config = new NetworkAgentConfig.Builder()
                .setLegacyType(ConnectivityManager.TYPE_WIFI)
                .setLegacyTypeName("WIFI")
                .setExplicitlySelected(false)
                .build();

        SsalWifiNetworkAgent agent =
                new SsalWifiNetworkAgent(context, Looper.getMainLooper(), nc, lp, score, config, provider);

        Network registered = null;
        Throwable lastErr = null;
        for (int attempt = 1; attempt <= MAX_REGISTER_ATTEMPTS; attempt++) {
            try {
                registered = agent.register();
                agent.markConnected();
                lastErr = null;
                break;
            } catch (Throwable t) {
                lastErr = t;
                System.err.println("GUEST_WIFI_AGENT_REGISTER_RETRY attempt=" + attempt + " err=" + t);
                Thread.sleep(1000L);
            }
        }
        if (lastErr != null) {
            throw new RuntimeException("Failed to register WifiAgent after retries", lastErr);
        }

        System.out.println("GUEST_WIFI_AGENT_READY=PASS net=" + registered);
        System.out.flush();
        Looper.loop();
    }
}
