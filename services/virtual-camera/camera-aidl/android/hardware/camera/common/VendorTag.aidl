package android.hardware.camera.common;
@VintfStability
parcelable VendorTag {
  long tagId;
  @utf8InCpp String tagName;
  android.hardware.camera.common.CameraMetadataType tagType;
}
