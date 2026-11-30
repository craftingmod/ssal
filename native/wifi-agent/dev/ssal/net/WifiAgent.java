package dev.ssal.net;

import android.Manifest;
import android.app.ActivityManager;
import android.content.Context;
import android.content.Intent;
import android.content.pm.PackageManager;
import android.net.ConnectivityManager;
import android.net.DhcpInfo;
import android.net.IpPrefix;
import android.net.LinkAddress;
import android.net.LinkProperties;
import android.net.Network;
import android.net.NetworkAgent;
import android.net.NetworkAgentConfig;
import android.net.NetworkCapabilities;
import android.net.NetworkProvider;
import android.net.NetworkScore;
import android.net.ProxyInfo;
import android.net.RouteInfo;
import android.net.TransportInfo;
import android.net.Uri;
import android.net.wifi.SupplicantState;
import android.net.wifi.WifiConfiguration;
import android.os.Binder;
import android.os.Handler;
import android.os.IBinder;
import android.os.Looper;
import android.os.Parcel;
import android.os.Parcelable;
import android.os.RemoteException;

import java.io.FileDescriptor;
import java.io.IOException;
import java.io.InputStream;
import java.io.PrintWriter;
import java.lang.reflect.Constructor;
import java.lang.reflect.Field;
import java.lang.reflect.Method;
import java.net.InetAddress;
import java.net.InetSocketAddress;
import java.net.ServerSocket;
import java.net.Socket;
import java.nio.charset.StandardCharsets;
import java.util.Arrays;
import java.util.Collections;
import java.util.HashMap;
import java.util.List;
import java.util.Map;

/**
 * Registers the Guest virtual network interface (default: eth0) with ConnectivityService
 * as a TRANSPORT_WIFI NetworkAgent and exposes an IWifiManager stub ("wifi" service)
 * so apps and dumpsys wifi see an active Wi-Fi connection.
 */
public final class WifiAgent {
    private static final String TAG = "SsalWifiAgent";
    private static final String SSID = "SSAL-WiFi";
    private static final String BSSID = "02:00:00:00:00:01";
    private static final int RSSI = -50;
    private static final int LINK_SPEED_MBPS = 866;
    private static final int FREQUENCY_MHZ = 5180;
    private static final int MAX_REGISTER_ATTEMPTS = 60;
    private static final String ADGUARD_PAC =
            "function FindProxyForURL(url, host) {\n"
            + "  if (url.substring(0, 6) === 'https:') return 'PROXY 10.242.0.1:29397; DIRECT';\n"
            + "  return 'DIRECT';\n"
            + "}\n";

    private static Uri startAdGuardPac(String guestAddress) throws IOException {
        byte[] script = ADGUARD_PAC.getBytes(StandardCharsets.US_ASCII);
        byte[] response = ("HTTP/1.1 200 OK\r\nContent-Type: application/x-ns-proxy-autoconfig\r\n"
                + "Connection: close\r\nContent-Length: " + script.length + "\r\n\r\n")
                .getBytes(StandardCharsets.US_ASCII);
        ServerSocket listener = new ServerSocket();
        try {
            listener.bind(new InetSocketAddress(guestAddress, 0));
        } catch (IOException e) {
            listener.close();
            throw e;
        }
        Thread server = new Thread(() -> {
            try (ServerSocket socket = listener) {
                while (!socket.isClosed()) {
                    try (Socket client = socket.accept()) {
                        client.setSoTimeout(1000);
                        if (readPacRequest(client.getInputStream())) {
                            client.getOutputStream().write(response);
                            client.getOutputStream().write(script);
                        }
                    } catch (IOException e) {
                        System.err.println("GUEST_ADGUARD_PAC_REQUEST_ERR=" + e);
                    }
                }
            } catch (IOException e) {
                System.err.println("GUEST_ADGUARD_PAC_ERR=" + e);
            }
        }, "ssal-adguard-pac");
        server.setDaemon(true);
        server.start();
        return Uri.parse("http://" + guestAddress + ":" + listener.getLocalPort() + "/proxy.pac");
    }

    private static boolean readPacRequest(InputStream input) throws IOException {
        byte[] end = { '\r', '\n', '\r', '\n' };
        int matched = 0;
        for (int i = 0; i < 4096; i++) {
            int next = input.read();
            if (next == -1) return false;
            matched = next == end[matched] ? matched + 1 : (next == '\r' ? 1 : 0);
            if (matched == end.length) return true;
        }
        return false;
    }

    private static final class SsalWifiNetworkAgent extends NetworkAgent {
        private final Context context;
        private final Looper looper;
        private final Handler handler;
        private final NetworkCapabilities capabilities;
        private final LinkProperties linkProperties;
        private final NetworkScore score;
        private final NetworkAgentConfig config;
        private final NetworkProvider provider;
        private volatile SsalWifiManagerService wifiService;

        SsalWifiNetworkAgent(
                Context context,
                Looper looper,
                NetworkCapabilities nc,
                LinkProperties lp,
                NetworkScore score,
                NetworkAgentConfig config,
                NetworkProvider provider) {
            super(context, looper, TAG, nc, lp, score, config, provider);
            this.context = context;
            this.looper = looper;
            this.handler = new Handler(looper);
            this.capabilities = nc;
            this.linkProperties = lp;
            this.score = score;
            this.config = config;
            this.provider = provider;
        }

        void setWifiService(SsalWifiManagerService service) {
            this.wifiService = service;
        }

        @Override
        public void onNetworkUnwanted() {
            System.out.println("GUEST_WIFI_AGENT_UNWANTED");
            System.out.flush();
            handler.postDelayed(new Runnable() {
                @Override
                public void run() {
                    try {
                        SsalWifiNetworkAgent newAgent = new SsalWifiNetworkAgent(
                                context, looper, capabilities, linkProperties, score, config, provider);
                        newAgent.setWifiService(wifiService);
                        Network net = newAgent.register();
                        newAgent.markConnected();
                        if (wifiService != null) {
                            wifiService.setCurrentNetwork(net);
                        }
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

    private static final class SsalWifiManagerService extends Binder {
        private static final String DESCRIPTOR = "android.net.wifi.IWifiManager";
        private static final String STATE_LISTENER = "android.net.wifi.IWifiStateChangedListener";
        private static final int WIFI_STATE_ENABLED = 3;
        private static final int WIFI_AP_STATE_DISABLED = 11;
        private static final long WIFI_FEATURE_INFRA = 1L;

        private final Map<Integer, String> txCodeToName = new HashMap<>();
        private final Map<String, Class<?>> methodReturnTypes = new HashMap<>();
        private final Object wifiInfo;
        private final DhcpInfo dhcpInfo;
        private final WifiConfiguration wifiConfig;
        private final String iface;
        private final String ip;
        private final String gateway;
        private final Handler mainHandler;
        private volatile Network currentNetwork;

        SsalWifiManagerService(
                Object wifiInfo,
                DhcpInfo dhcpInfo,
                WifiConfiguration wifiConfig,
                String iface,
                String ip,
                String gateway,
                Network currentNetwork,
                Handler mainHandler) {
            this.wifiInfo = wifiInfo;
            this.dhcpInfo = dhcpInfo;
            this.wifiConfig = wifiConfig;
            this.iface = iface;
            this.ip = ip;
            this.gateway = gateway;
            this.currentNetwork = currentNetwork;
            this.mainHandler = mainHandler;
            inspectInterface();
        }

        private static Parcelable newParceledListSlice(Class<?> sliceClass, List<?> items) {
            try {
                Class<?> plsCls =
                        sliceClass != null
                                ? sliceClass
                                : Class.forName("android.content.pm.ParceledListSlice");
                if (items == null || items.isEmpty()) {
                    try {
                        return (Parcelable) plsCls.getMethod("emptyList").invoke(null);
                    } catch (Throwable ignored) {
                        return (Parcelable)
                                plsCls.getConstructor(List.class).newInstance(Collections.emptyList());
                    }
                }
                return (Parcelable) plsCls.getConstructor(List.class).newInstance(items);
            } catch (Throwable t) {
                System.err.println("GUEST_WIFI_SERVICE_PLS_WARN=" + t);
                return null;
            }
        }

        void setCurrentNetwork(Network network) {
            this.currentNetwork = network;
        }

        int getMappedMethodCount() {
            return txCodeToName.size();
        }

        private void inspectInterface() {
            try {
                Class<?> stubCls = Class.forName(DESCRIPTOR + "$Stub");
                for (Field field : stubCls.getDeclaredFields()) {
                    String name = field.getName();
                    if (name.startsWith("TRANSACTION_") && field.getType() == int.class) {
                        field.setAccessible(true);
                        int code = field.getInt(null);
                        txCodeToName.put(code, name.substring("TRANSACTION_".length()));
                    }
                }
            } catch (Throwable t) {
                System.err.println("GUEST_WIFI_SERVICE_STUB_INSPECT_WARN=" + t);
            }
            try {
                Class<?> ifaceCls = Class.forName(DESCRIPTOR);
                for (Method m : ifaceCls.getMethods()) {
                    methodReturnTypes.put(m.getName(), m.getReturnType());
                }
            } catch (Throwable t) {
                System.err.println("GUEST_WIFI_SERVICE_IFACE_INSPECT_WARN=" + t);
            }
        }

        @Override
        public String getInterfaceDescriptor() {
            return DESCRIPTOR;
        }

        @Override
        protected boolean onTransact(int code, Parcel data, Parcel reply, int flags)
                throws RemoteException {
            String methodName = txCodeToName.get(code);
            if (methodName == null) {
                return super.onTransact(code, data, reply, flags);
            }

            data.enforceInterface(DESCRIPTOR);
            switch (methodName) {
                case "getWifiEnabledState":
                    reply.writeNoException();
                    reply.writeInt(WIFI_STATE_ENABLED);
                    return true;
                case "addWifiStateChangedListener":
                case "removeWifiStateChangedListener":
                    enforceWifiStatePermission();
                    IBinder listener = data.readStrongBinder();
                    data.enforceNoDataAvail();
                    if (listener == null) {
                        throw new IllegalArgumentException("listener must not be null");
                    }
                    if (methodName.equals("addWifiStateChangedListener")) {
                        // The virtual radio stays enabled, so only the initial callback is needed.
                        mainHandler.post(() -> notifyWifiStateListener(listener));
                    }
                    reply.writeNoException();
                    return true;
                case "isWifiEnabled":
                case "setWifiEnabled":
                case "is5GHzBandSupported":
                    reply.writeNoException();
                    reply.writeInt(1);
                    return true;
                case "getConnectionInfo":
                    reply.writeNoException();
                    if (wifiInfo instanceof Parcelable) {
                        reply.writeInt(1);
                        ((Parcelable) wifiInfo).writeToParcel(
                                reply, Parcelable.PARCELABLE_WRITE_RETURN_VALUE);
                    } else {
                        reply.writeInt(0);
                    }
                    return true;
                case "getDhcpInfo":
                    reply.writeNoException();
                    if (dhcpInfo != null) {
                        reply.writeInt(1);
                        dhcpInfo.writeToParcel(
                                reply, Parcelable.PARCELABLE_WRITE_RETURN_VALUE);
                    } else {
                        reply.writeInt(0);
                    }
                    return true;
                case "getCurrentNetwork":
                    reply.writeNoException();
                    Network net = currentNetwork;
                    if (net != null) {
                        reply.writeInt(1);
                        net.writeToParcel(reply, Parcelable.PARCELABLE_WRITE_RETURN_VALUE);
                    } else {
                        reply.writeInt(0);
                    }
                    return true;
                case "getSupportedFeatures":
                    reply.writeNoException();
                    reply.writeLong(WIFI_FEATURE_INFRA);
                    return true;
                case "getWifiApEnabledState":
                    reply.writeNoException();
                    reply.writeInt(WIFI_AP_STATE_DISABLED);
                    return true;
                case "getScanResults":
                    reply.writeNoException();
                    reply.writeTypedList(Collections.emptyList());
                    return true;
                case "getConfiguredNetworks":
                case "getPrivilegedConfiguredNetworks":
                    reply.writeNoException();
                    Parcelable cfgSlice = newParceledListSlice(
                            methodReturnTypes.get(methodName),
                            wifiConfig != null
                                    ? Collections.singletonList(wifiConfig)
                                    : Collections.emptyList());
                    if (cfgSlice != null) {
                        reply.writeInt(1);
                        cfgSlice.writeToParcel(reply, Parcelable.PARCELABLE_WRITE_RETURN_VALUE);
                    } else {
                        reply.writeInt(0);
                    }
                    return true;
                case "getCountryCode":
                    reply.writeNoException();
                    reply.writeString("US");
                    return true;
                case "getVerboseLoggingLevel":
                    reply.writeNoException();
                    reply.writeInt(0);
                    return true;
                case "calculateSignalLevel":
                case "getMaxSignalLevel":
                    reply.writeNoException();
                    reply.writeInt(4);
                    return true;
                default:
                    reply.writeNoException();
                    writeDefaultForType(reply, methodReturnTypes.get(methodName));
                    return true;
            }
        }

        private static void enforceWifiStatePermission() {
            int permission;
            try {
                permission = (Integer) ActivityManager.class.getMethod("checkComponentPermission",
                        String.class, int.class, int.class, boolean.class)
                        .invoke(null, Manifest.permission.ACCESS_WIFI_STATE, Binder.getCallingUid(),
                                -1, true);
            } catch (ReflectiveOperationException e) {
                throw new SecurityException("Cannot check ACCESS_WIFI_STATE", e);
            }
            if (permission != PackageManager.PERMISSION_GRANTED) {
                throw new SecurityException("ACCESS_WIFI_STATE required");
            }
        }

        private static void notifyWifiStateListener(IBinder binder) {
            try {
                Object listener = Class.forName(STATE_LISTENER + "$Stub")
                        .getMethod("asInterface", IBinder.class).invoke(null, binder);
                Class.forName(STATE_LISTENER).getMethod("onWifiStateChanged").invoke(listener);
            } catch (ReflectiveOperationException e) {
                System.err.println("GUEST_WIFI_STATE_CALLBACK_WARN=" + e);
            }
        }

        private static void writeDefaultForType(Parcel reply, Class<?> returnType) {
            if (returnType == null || returnType == void.class || returnType == Void.class) {
                return;
            }
            if (returnType == boolean.class
                    || returnType == int.class
                    || returnType == short.class
                    || returnType == byte.class
                    || returnType == char.class) {
                reply.writeInt(0);
            } else if (returnType == long.class) {
                reply.writeLong(0L);
            } else if (returnType == float.class) {
                reply.writeFloat(0.0f);
            } else if (returnType == double.class) {
                reply.writeDouble(0.0d);
            } else if (returnType == String.class) {
                reply.writeString(null);
            } else if (List.class.isAssignableFrom(returnType)) {
                reply.writeInt(0);
            } else if ("ParceledListSlice".equals(returnType.getSimpleName())) {
                Parcelable slice = newParceledListSlice(returnType, Collections.emptyList());
                if (slice != null) {
                    reply.writeInt(1);
                    slice.writeToParcel(reply, Parcelable.PARCELABLE_WRITE_RETURN_VALUE);
                } else {
                    reply.writeInt(0);
                }
            } else {
                reply.writeInt(0);
            }
        }

        @Override
        protected void dump(FileDescriptor fd, PrintWriter pw, String[] args) {
            pw.println("SSAL Virtual Wi-Fi Service");
            pw.println("Wi-Fi is enabled");
            pw.println("Interface: " + iface);
            pw.println("SSID: " + SSID);
            pw.println("BSSID: " + BSSID);
            pw.println("IP: " + ip + " Gateway: " + gateway + " DNS: 8.8.8.8, 1.1.1.1");
            pw.println("RSSI: " + RSSI + " dBm LinkSpeed: " + LINK_SPEED_MBPS + " Mbps Frequency: " + FREQUENCY_MHZ + " MHz");
            pw.println("Network: " + currentNetwork);
            pw.println("Mapped IWifiManager transactions: " + txCodeToName.size());
        }
    }

    private static Object buildWifiInfo(String ip) {
        try {
            Class<?> builderCls = Class.forName("android.net.wifi.WifiInfo$Builder");
            Object builder = builderCls.getConstructor().newInstance();
            try {
                builderCls.getMethod("setSsid", byte[].class)
                        .invoke(builder, SSID.getBytes(StandardCharsets.UTF_8));
            } catch (Throwable ignored) {
            }
            try {
                builderCls.getMethod("setBssid", String.class).invoke(builder, BSSID);
            } catch (Throwable ignored) {
            }
            try {
                builderCls.getMethod("setRssi", int.class).invoke(builder, RSSI);
            } catch (Throwable ignored) {
            }
            try {
                builderCls.getMethod("setCurrentSecurityType", int.class).invoke(builder, 2);
            } catch (Throwable ignored) {
            }
            Object info = builderCls.getMethod("build").invoke(builder);
            if (info != null) {
                Class<?> infoCls = info.getClass();
                try {
                    infoCls.getMethod("setLinkSpeed", int.class).invoke(info, LINK_SPEED_MBPS);
                } catch (Throwable ignored) {
                }
                try {
                    infoCls.getMethod("setTxLinkSpeedMbps", int.class).invoke(info, LINK_SPEED_MBPS);
                } catch (Throwable ignored) {
                }
                try {
                    infoCls.getMethod("setRxLinkSpeedMbps", int.class).invoke(info, LINK_SPEED_MBPS);
                } catch (Throwable ignored) {
                }
                try {
                    infoCls.getMethod("setFrequency", int.class).invoke(info, FREQUENCY_MHZ);
                } catch (Throwable ignored) {
                }
                try {
                    infoCls.getMethod("setNetworkId", int.class).invoke(info, 1);
                } catch (Throwable ignored) {
                }
                try {
                    infoCls.getMethod("setInetAddress", InetAddress.class)
                            .invoke(info, InetAddress.getByName(ip));
                } catch (Throwable ignored) {
                }
                try {
                    infoCls.getMethod("setSupplicantState", SupplicantState.class)
                            .invoke(info, SupplicantState.COMPLETED);
                } catch (Throwable ignored) {
                }
                try {
                    infoCls.getMethod("setIsPrimary", boolean.class).invoke(info, true);
                } catch (Throwable ignored) {
                }
            }
            return info;
        } catch (Throwable t) {
            System.err.println("GUEST_WIFI_AGENT_WIFIINFO_WARN=" + t);
            return null;
        }
    }

    @SuppressWarnings("deprecation")
    private static WifiConfiguration buildWifiConfiguration() {
        WifiConfiguration cfg = new WifiConfiguration();
        cfg.networkId = 1;
        cfg.SSID = "\"" + SSID + "\"";
        cfg.BSSID = BSSID;
        cfg.status = WifiConfiguration.Status.CURRENT;
        cfg.allowedKeyManagement.set(WifiConfiguration.KeyMgmt.WPA_PSK);
        try {
            cfg.getClass().getMethod("setSecurityParams", int.class).invoke(cfg, 2);
        } catch (Throwable ignored) {
        }
        return cfg;
    }

    private static int ipToLittleEndianInt(String ip) throws Exception {
        byte[] b = InetAddress.getByName(ip).getAddress();
        return (b[0] & 0xFF)
                | ((b[1] & 0xFF) << 8)
                | ((b[2] & 0xFF) << 16)
                | ((b[3] & 0xFF) << 24);
    }

    private static DhcpInfo buildDhcpInfo(String ip, String gateway) {
        try {
            DhcpInfo dhcp = new DhcpInfo();
            dhcp.ipAddress = ipToLittleEndianInt(ip);
            dhcp.gateway = ipToLittleEndianInt(gateway);
            dhcp.netmask = ipToLittleEndianInt("255.255.255.0");
            dhcp.dns1 = ipToLittleEndianInt("8.8.8.8");
            dhcp.dns2 = ipToLittleEndianInt("1.1.1.1");
            dhcp.serverAddress = ipToLittleEndianInt(gateway);
            dhcp.leaseDuration = 86400;
            return dhcp;
        } catch (Throwable t) {
            System.err.println("GUEST_WIFI_AGENT_DHCPINFO_WARN=" + t);
            return null;
        }
    }

    private static NetworkCapabilities buildCapabilities(Object wifiInfo) throws Exception {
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

        // Android 12+/15+ default NetworkRequest requires NOT_VCN_MANAGED (28) and NOT_BANDWIDTH_CONSTRAINED (37).
        for (int optCap : new int[] { 28, 37 }) {
            try {
                addCap.invoke(builder, optCap);
            } catch (Throwable ignored) {
            }
        }

        builderCls.getMethod("setLinkUpstreamBandwidthKbps", int.class).invoke(builder, 100_000);
        builderCls.getMethod("setLinkDownstreamBandwidthKbps", int.class).invoke(builder, 100_000);

        try {
            builderCls.getMethod("setSignalStrength", int.class).invoke(builder, RSSI);
        } catch (Throwable ignored) {
        }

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
        Handler mainHandler = new Handler(Looper.getMainLooper());

        Class<?> smCls = Class.forName("android.os.ServiceManager");
        Method getService = smCls.getMethod("getService", String.class);
        Method checkService = smCls.getMethod("checkService", String.class);
        Method addService = smCls.getMethod("addService", String.class, IBinder.class);

        Object wifiInfo = buildWifiInfo(ip);
        DhcpInfo dhcpInfo = buildDhcpInfo(ip, gateway);
        WifiConfiguration wifiConfig = buildWifiConfiguration();
        SsalWifiManagerService wifiService =
                new SsalWifiManagerService(wifiInfo, dhcpInfo, wifiConfig, iface, ip, gateway,
                        null, mainHandler);
        Throwable addErr = null;
        for (int attempt = 1; attempt <= 30; attempt++) {
            try {
                addService.invoke(null, "wifi", wifiService);
                addErr = null;
                break;
            } catch (Throwable t) {
                addErr = t;
                Thread.sleep(200L);
            }
        }
        if (addErr == null) {
            System.out.println("GUEST_WIFI_SERVICE_READY=PASS methods=" + wifiService.getMappedMethodCount());
            System.out.flush();
        } else {
            System.err.println("GUEST_WIFI_SERVICE_ERR=" + addErr);
            System.err.flush();
        }

        while (true) {
            try {
                if (checkService.invoke(null, "wifi") != wifiService) {
                    addService.invoke(null, "wifi", wifiService);
                    System.out.println("GUEST_WIFI_SERVICE_RECLAIMED");
                    System.out.flush();
                }
            } catch (Throwable ignored) {
            }
            IBinder binder = (IBinder) getService.invoke(null, "connectivity");
            if (binder != null) {
                break;
            }
            Thread.sleep(50L);
        }

        try {
            addService.invoke(null, "wifi", wifiService);
        } catch (Throwable t) {
            System.err.println("GUEST_WIFI_SERVICE_RECLAIM_ERR=" + t);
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

        NetworkCapabilities nc = buildCapabilities(wifiInfo);
        LinkProperties lp = buildLinkProperties(iface, ip, prefixLen, gateway);
        if ("1".equals(System.getenv("SSAL_ADGUARD_PROXY"))) {
            Uri pac = startAdGuardPac(ip);
            LinkProperties.class.getMethod("setHttpProxy", ProxyInfo.class)
                    .invoke(lp, ProxyInfo.buildPacProxy(pac));
            System.out.println("GUEST_ADGUARD_PAC=" + pac);
        }
        NetworkScore score = new NetworkScore.Builder()
                .setLegacyInt(60)
                .setTransportPrimary(true)
                .build();
        NetworkAgentConfig.Builder configBuilder = new NetworkAgentConfig.Builder()
                .setLegacyType(ConnectivityManager.TYPE_WIFI)
                .setLegacyTypeName("WIFI")
                .setExplicitlySelected(false);
        try {
            configBuilder.getClass().getMethod("setAcceptUnvalidated", boolean.class)
                    .invoke(configBuilder, true);
        } catch (Throwable ignored) {
        }
        NetworkAgentConfig config = configBuilder.build();

        SsalWifiNetworkAgent agent =
                new SsalWifiNetworkAgent(context, Looper.getMainLooper(), nc, lp, score, config, provider);
        agent.setWifiService(wifiService);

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

        wifiService.setCurrentNetwork(registered);
        System.out.println("GUEST_WIFI_AGENT_READY=PASS net=" + registered);
        System.out.flush();

        final boolean[] broadcastSent = { sendWifiEnabledBroadcast(context) };

        mainHandler.postDelayed(new Runnable() {
            private int iteration = 0;

            @Override
            public void run() {
                iteration++;
                try {
                    if (checkService.invoke(null, "wifi") != wifiService) {
                        addService.invoke(null, "wifi", wifiService);
                        System.out.println("GUEST_WIFI_SERVICE_RECLAIMED");
                        System.out.flush();
                        broadcastSent[0] = sendWifiEnabledBroadcast(context);
                    } else if (!broadcastSent[0]) {
                        broadcastSent[0] = sendWifiEnabledBroadcast(context);
                    }
                } catch (Throwable t) {
                    System.err.println("GUEST_WIFI_WATCHDOG_WARN=" + t);
                }
                if (iteration < 60) {
                    mainHandler.postDelayed(this, 1000L);
                }
            }
        }, 1000L);

        Looper.loop();
    }

    private static boolean sendWifiEnabledBroadcast(Context context) {
        try {
            Intent intent = new Intent("android.net.wifi.WIFI_STATE_CHANGED");
            intent.putExtra("wifi_state", SsalWifiManagerService.WIFI_STATE_ENABLED);
            intent.putExtra("previous_wifi_state", 2);
            context.sendStickyBroadcast(intent);
            return true;
        } catch (Throwable t) {
            System.err.println("GUEST_WIFI_BROADCAST_WARN=" + t);
            return false;
        }
    }
}
