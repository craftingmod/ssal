package android.net;

/** Compile-only stub for @SystemApi NetworkScore (never packaged into DEX). */
public final class NetworkScore {
    private NetworkScore() {
    }

    public static final class Builder {
        public Builder() {
        }

        public Builder setLegacyInt(int legacyInt) {
            return this;
        }

        public Builder setTransportPrimary(boolean isPrimary) {
            return this;
        }

        public NetworkScore build() {
            return new NetworkScore();
        }
    }
}
