# R7 acceptance environment (source this file).
# R7_MODE=debug|release (selects built .app), R7_LAB optional lab root.
: "${R7_LAB:=/private/tmp/muxlayer-cleanup-r3-final-r7-lab}"
export R3_LAB="$R7_LAB"
export LAB="$R7_LAB"
export MUXLAYER_DATA_DIR_ID="com.mengmian.agentgate.cleanup-r7-acceptance"
export R7_BUNDLE_ID="$MUXLAYER_DATA_DIR_ID"
