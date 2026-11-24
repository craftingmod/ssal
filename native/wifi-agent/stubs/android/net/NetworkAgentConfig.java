package android.net;

/** Compile-only stub for @SystemApi NetworkAgentConfig (never packaged into DEX). */
public final class NetworkAgentConfig {
    private NetworkAgentConfig() {
    }

    public static final class Builder {
        public Builder() {
        }

        public Builder setLegacyType(int legacyType) {
            return this;
        }

        public Builder setLegacyTypeName(String legacyTypeName) {
            return this;
        }

        public Builder setExplicitlySelected(boolean explicitlySelected) {
            return this;
        }

        public NetworkAgentConfig build() {
            return new NetworkAgentConfig();
        }
    }
}
