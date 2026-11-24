package android.net;

import android.content.Context;
import android.os.Looper;

/** Compile-only stub for @SystemApi NetworkAgent (never packaged into DEX). */
public abstract class NetworkAgent {
    public NetworkAgent(
            Context context,
            Looper looper,
            String logTag,
            NetworkCapabilities nc,
            LinkProperties lp,
            NetworkScore score,
            NetworkAgentConfig config,
            NetworkProvider provider) {
    }

    public Network register() {
        return null;
    }

    public void markConnected() {
    }

    public void unregister() {
    }

    public final void sendNetworkCapabilities(NetworkCapabilities networkCapabilities) {
    }

    public final void sendLinkProperties(LinkProperties linkProperties) {
    }

    public final void sendNetworkScore(NetworkScore score) {
    }

    public void onNetworkUnwanted() {
    }
}
