<!-- base -->
#### 2560x1440, 60 fps, 3 s clips

| clip | encoder | Mbps (after 1st frame) | keyframe KB | p50 KB | p95 KB | max P-frame KB | PSNR-Y | text PSNR | worst-frame text PSNR | SSIM-Y |
|---|---|---|---|---|---|---|---|---|---|---|
| idle | x265 ultrafast ABR 30 (VT proxy) | 2.84 | 225.4 | 0.2 | 44.0 | 149.5 | 55.92 | 49.2 | 32.14 | 0.9988 |
| idle | x265 ultrafast CBR 30, 2-frame VBV | 3.65 | 91.0 | 0.2 | 40.3 | 70.1 | 45.46 | 36.2 | 18.16 | 0.9956 |
| idle | x265 superfast ABR 30 | 1.79 | 124.1 | 0.2 | 26.0 | 93.6 | 58.79 | 51.07 | 34.9 | 0.9995 |
| idle | x265 ultrafast CRF 22 | 0.20 | 403.2 | 0.2 | 0.2 | 24.1 | 50.67 | 43.74 | 42.37 | 0.9970 |
| idle | x264 ultrafast ABR 30 | 7.71 | 198.4 | 15.4 | 31.7 | 79.0 | 60.51 | 52.3 | 36.62 | 0.9997 |
| typing | x265 ultrafast ABR 30 (VT proxy) | 2.41 | 208.5 | 0.2 | 32.5 | 129.1 | 57.31 | 50.22 | 33.23 | 0.9990 |
| typing | x265 ultrafast CBR 30, 2-frame VBV | 3.11 | 95.6 | 0.2 | 37.2 | 77.4 | 47.25 | 37.54 | 19.3 | 0.9969 |
| typing | x265 superfast ABR 30 | 1.49 | 109.6 | 0.2 | 19.1 | 85.9 | 60.01 | 52.01 | 36.14 | 0.9996 |
| typing | x265 ultrafast CRF 22 | 0.20 | 342.1 | 0.2 | 0.7 | 17.7 | 51.33 | 43.82 | 42.48 | 0.9975 |
| typing | x264 ultrafast ABR 30 | 7.40 | 167.8 | 14.5 | 27.7 | 65.5 | 61.39 | 52.75 | 36.79 | 0.9997 |
| scroll | x265 ultrafast ABR 30 (VT proxy) | 7.14 | 162.9 | 12.6 | 29.7 | 69.2 | 60.06 | 50.34 | 34.55 | 0.9995 |
| scroll | x265 ultrafast CBR 30, 2-frame VBV | 7.20 | 86.6 | 12.6 | 30.8 | 55.5 | 55.0 | 44.49 | 26.4 | 0.9988 |
| scroll | x265 superfast ABR 30 | 4.20 | 97.2 | 7.1 | 19.8 | 41.4 | 63.68 | 52.13 | 36.85 | 0.9999 |
| scroll | x265 ultrafast CRF 22 | 2.26 | 253.0 | 4.4 | 6.6 | 8.0 | 49.04 | 38.83 | 37.83 | 0.9965 |
| scroll | x264 ultrafast ABR 30 | 5.11 | 142.7 | 8.7 | 24.1 | 44.4 | 65.28 | 53.41 | 37.63 | 0.9999 |
| drag | x265 ultrafast ABR 30 (VT proxy) | 6.26 | 138.0 | 10.5 | 26.5 | 121.9 | 59.21 | 51.63 | 34.57 | 0.9992 |
| drag | x265 ultrafast CBR 30, 2-frame VBV | 6.32 | 105.1 | 11.1 | 31.5 | 52.1 | 57.11 | 48.46 | 29.93 | 0.9989 |
| drag | x265 superfast ABR 30 | 5.86 | 71.7 | 10.3 | 18.1 | 96.8 | 60.85 | 53.21 | 37.47 | 0.9994 |
| drag | x265 ultrafast CRF 22 | 0.61 | 209.8 | 1.1 | 2.3 | 7.5 | 53.44 | 44.68 | 42.58 | 0.9981 |
| drag | x264 ultrafast ABR 30 | 13.23 | 113.4 | 28.6 | 34.4 | 70.0 | 61.86 | 53.51 | 38.0 | 0.9996 |
| video | x265 ultrafast ABR 30 (VT proxy) | 29.81 | 64.1 | 51.5 | 93.4 | 185.8 | 39.55 | 36.9 | 35.52 | 0.8991 |
| video | x265 ultrafast CBR 30, 2-frame VBV | 29.40 | 64.1 | 59.4 | 71.9 | 80.6 | 39.54 | 36.88 | 35.51 | 0.8995 |
| video | x265 superfast ABR 30 | 29.84 | 62.8 | 52.1 | 93.9 | 189.1 | 39.56 | 37.3 | 35.11 | 0.8995 |
| video | x265 ultrafast CRF 22 | 3.74 | 440.9 | 7.4 | 9.5 | 10.1 | 39.19 | 34.29 | 32.36 | 0.8951 |
| video | x264 ultrafast ABR 30 | 30.29 | 123.0 | 57.0 | 125.2 | 135.0 | 39.3 | 38.75 | 36.86 | 0.8960 |

#### 1920x1080, 60 fps, 3 s clips

| clip | encoder | Mbps (after 1st frame) | keyframe KB | p50 KB | p95 KB | max P-frame KB | PSNR-Y | text PSNR | worst-frame text PSNR | SSIM-Y |
|---|---|---|---|---|---|---|---|---|---|---|
| idle | x265 ultrafast ABR 30 (VT proxy) | 1.48 | 187.1 | 0.2 | 23.9 | 87.6 | 58.54 | 53.11 | 36.59 | 0.9992 |
| idle | x265 ultrafast CBR 30, 2-frame VBV | 2.03 | 105.4 | 0.2 | 26.9 | 67.2 | 50.1 | 42.27 | 23.0 | 0.9977 |
| idle | x265 superfast ABR 30 | 1.15 | 119.5 | 0.2 | 8.1 | 60.7 | 60.26 | 54.33 | 38.63 | 0.9995 |
| idle | x265 ultrafast CRF 22 | 0.13 | 253.5 | 0.1 | 0.1 | 15.9 | 50.42 | 43.99 | 42.61 | 0.9973 |
| idle | x264 ultrafast ABR 30 | 7.26 | 170.6 | 13.8 | 18.4 | 61.9 | 61.93 | 55.29 | 40.38 | 0.9997 |
| typing | x265 ultrafast ABR 30 (VT proxy) | 1.26 | 167.9 | 0.2 | 22.1 | 65.4 | 59.55 | 53.89 | 37.65 | 0.9994 |
| typing | x265 ultrafast CBR 30, 2-frame VBV | 1.73 | 97.9 | 0.2 | 22.0 | 69.8 | 51.81 | 43.65 | 23.76 | 0.9983 |
| typing | x265 superfast ABR 30 | 0.99 | 107.7 | 0.2 | 4.4 | 61.4 | 61.16 | 55.2 | 39.76 | 0.9996 |
| typing | x265 ultrafast CRF 22 | 0.14 | 213.4 | 0.1 | 0.5 | 13.5 | 51.16 | 44.15 | 42.74 | 0.9978 |
| typing | x264 ultrafast ABR 30 | 6.89 | 146.6 | 13.1 | 17.3 | 55.8 | 62.57 | 55.68 | 40.47 | 0.9997 |
| scroll | x265 ultrafast ABR 30 (VT proxy) | 20.16 | 131.6 | 41.8 | 47.7 | 54.7 | 63.88 | 54.18 | 38.94 | 0.9999 |
| scroll | x265 ultrafast CBR 30, 2-frame VBV | 15.92 | 93.2 | 32.0 | 45.5 | 64.2 | 59.69 | 49.84 | 32.62 | 0.9996 |
| scroll | x265 superfast ABR 30 | 17.41 | 80.1 | 35.7 | 40.0 | 44.9 | 67.17 | 56.06 | 40.96 | 1.0000 |
| scroll | x265 ultrafast CRF 22 | 2.43 | 155.3 | 4.9 | 7.0 | 8.4 | 49.71 | 39.95 | 39.15 | 0.9975 |
| scroll | x264 ultrafast ABR 30 | 21.30 | 117.0 | 44.7 | 48.8 | 51.9 | 67.98 | 56.95 | 42.89 | 1.0000 |
| drag | x265 ultrafast ABR 30 (VT proxy) | 4.40 | 111.5 | 8.0 | 10.6 | 86.7 | 60.08 | 54.9 | 38.85 | 0.9992 |
| drag | x265 ultrafast CBR 30, 2-frame VBV | 4.48 | 107.0 | 8.1 | 18.7 | 57.6 | 59.49 | 54.46 | 37.89 | 0.9991 |
| drag | x265 superfast ABR 30 | 3.99 | 73.5 | 7.4 | 9.8 | 99.1 | 61.13 | 55.88 | 40.86 | 0.9994 |
| drag | x265 ultrafast CRF 22 | 0.45 | 134.5 | 0.8 | 1.6 | 4.8 | 52.92 | 44.84 | 42.78 | 0.9979 |
| drag | x264 ultrafast ABR 30 | 11.21 | 100.7 | 23.4 | 27.5 | 92.7 | 62.34 | 57.32 | 41.46 | 0.9995 |
| video | x265 ultrafast ABR 30 (VT proxy) | 29.43 | 168.7 | 60.2 | 65.5 | 127.1 | 39.7 | 37.35 | 35.26 | 0.9067 |
| video | x265 ultrafast CBR 30, 2-frame VBV | 29.46 | 78.2 | 59.5 | 64.7 | 73.3 | 39.7 | 37.35 | 35.89 | 0.9052 |
| video | x265 superfast ABR 30 | 29.55 | 171.0 | 60.6 | 65.7 | 130.0 | 39.73 | 37.83 | 36.37 | 0.9062 |
| video | x265 ultrafast CRF 22 | 2.81 | 259.8 | 5.4 | 7.1 | 7.6 | 39.01 | 33.58 | 31.23 | 0.8943 |
| video | x264 ultrafast ABR 30 | 29.55 | 202.3 | 48.5 | 91.7 | 96.4 | 39.3 | 38.87 | 37.08 | 0.8996 |

<!-- sweep -->
| clip (1440p) | x265 ultrafast | Mbps used | keyframe KB | max P-frame KB | text PSNR | worst-frame text PSNR | SSIM-Y |
|---|---|---|---|---|---|---|---|
| typing | ABR 2 | 1.18 | 12.1 | 26.7 | 24.34 | 14.19 | 0.9618 |
| typing | ABR 4 | 1.80 | 29.7 | 37.1 | 29.62 | 17.16 | 0.9809 |
| typing | ABR 8 | 2.48 | 70.9 | 72.2 | 36.46 | 21.83 | 0.9928 |
| typing | ABR 15 | 2.87 | 132.6 | 153.0 | 43.53 | 27.26 | 0.9975 |
| typing | ABR 30 | 2.41 | 208.5 | 129.1 | 50.22 | 33.23 | 0.9990 |
| typing | ABR 60 | 1.75 | 295.0 | 122.4 | 55.04 | 39.29 | 0.9995 |
| typing | CRF 14 | 0.22 | 483.1 | 20.0 | 50.96 | 49.92 | 0.9993 |
| typing | CRF 18 | 0.22 | 407.2 | 18.7 | 47.42 | 46.16 | 0.9987 |
| typing | CRF 22 | 0.20 | 342.1 | 17.7 | 43.82 | 42.48 | 0.9975 |
| typing | CRF 26 | 0.19 | 279.8 | 13.7 | 39.8 | 38.43 | 0.9948 |
| typing | CRF 30 | 0.18 | 222.4 | 16.9 | 35.84 | 34.34 | 0.9898 |
| scroll | ABR 2 | 1.45 | 6.9 | 14.0 | 25.05 | 15.64 | 0.9729 |
| scroll | ABR 4 | 2.54 | 19.5 | 38.8 | 29.89 | 18.56 | 0.9860 |
| scroll | ABR 8 | 4.24 | 49.2 | 48.7 | 36.39 | 22.94 | 0.9948 |
| scroll | ABR 15 | 6.36 | 98.5 | 72.4 | 43.35 | 28.46 | 0.9983 |
| scroll | ABR 30 | 7.14 | 162.9 | 69.2 | 50.34 | 34.55 | 0.9995 |
| scroll | ABR 60 | 7.11 | 238.7 | 78.0 | 54.85 | 40.78 | 0.9998 |
| scroll | CRF 14 | 3.52 | 367.3 | 12.0 | 46.58 | 45.51 | 0.9992 |
| scroll | CRF 18 | 2.88 | 307.4 | 9.2 | 42.73 | 41.76 | 0.9983 |
| scroll | CRF 22 | 2.26 | 253.0 | 8.0 | 38.83 | 37.83 | 0.9965 |
| scroll | CRF 26 | 1.70 | 199.7 | 7.0 | 34.73 | 33.76 | 0.9927 |
| scroll | CRF 30 | 1.22 | 151.5 | 4.3 | 30.73 | 29.81 | 0.9866 |
| drag | ABR 2 | 0.97 | 11.8 | 14.2 | 26.53 | 14.58 | 0.9845 |
| drag | ABR 4 | 1.68 | 29.0 | 24.6 | 32.76 | 18.67 | 0.9931 |
| drag | ABR 8 | 4.01 | 59.0 | 69.2 | 39.71 | 23.77 | 0.9971 |
| drag | ABR 15 | 5.83 | 92.3 | 124.6 | 45.62 | 28.53 | 0.9985 |
| drag | ABR 30 | 6.26 | 138.0 | 121.9 | 51.63 | 34.57 | 0.9992 |
| drag | ABR 60 | 6.05 | 191.1 | 114.1 | 55.8 | 40.58 | 0.9994 |
| drag | CRF 14 | 1.48 | 304.3 | 16.6 | 51.49 | 49.89 | 0.9992 |
| drag | CRF 18 | 0.93 | 250.8 | 10.9 | 48.22 | 46.23 | 0.9988 |
| drag | CRF 22 | 0.61 | 209.8 | 7.5 | 44.68 | 42.58 | 0.9981 |
| drag | CRF 26 | 0.42 | 172.1 | 8.4 | 40.88 | 38.6 | 0.9968 |
| drag | CRF 30 | 0.30 | 137.8 | 7.8 | 36.98 | 34.57 | 0.9944 |
| video | ABR 2 | 1.93 | 5.7 | 5.8 | 30.02 | 19.87 | 0.8922 |
| video | ABR 4 | 4.05 | 8.7 | 17.4 | 33.77 | 25.28 | 0.8928 |
| video | ABR 8 | 8.21 | 13.4 | 28.9 | 35.42 | 29.48 | 0.8926 |
| video | ABR 15 | 15.25 | 21.9 | 48.6 | 36.17 | 33.4 | 0.8945 |
| video | ABR 30 | 29.81 | 64.1 | 185.8 | 36.9 | 35.52 | 0.8991 |
| video | ABR 60 | 59.12 | 441.1 | 368.6 | 37.92 | 36.34 | 0.9111 |
| video | CRF 14 | 127.48 | 1124.7 | 293.5 | 39.79 | 38.16 | 0.9346 |
| video | CRF 18 | 21.26 | 755.9 | 51.1 | 36.48 | 34.96 | 0.8991 |
| video | CRF 22 | 3.74 | 440.9 | 10.1 | 34.29 | 32.36 | 0.8951 |
| video | CRF 26 | 2.08 | 143.8 | 5.7 | 31.99 | 29.95 | 0.8938 |
| video | CRF 30 | 1.37 | 33.5 | 3.8 | 29.59 | 27.35 | 0.8925 |

<!-- scale_fps -->
Downscale, encode (x265 ultrafast, constant QP 24), decode, bicubic upscale back to 2560x1440, compare with the source:

| clip | scale | Mbps (after 1st frame) | keyframe KB | total bytes vs native | PSNR-Y | text PSNR | SSIM-Y |
|---|---|---|---|---|---|---|---|
| idle | 1.0 | 0.08 | 364.7 | 100% | 47.75 | 40.32 | 0.9951 |
| idle | 0.75 | 0.06 | 204.9 | 57% | 30.32 | 19.74 | 0.9715 |
| idle | 0.5 | 0.04 | 100.2 | 29% | 26.28 | 15.66 | 0.9401 |
| typing | 1.0 | 0.10 | 310.4 | 100% | 48.43 | 40.4 | 0.9958 |
| typing | 0.75 | 0.07 | 174.5 | 57% | 30.82 | 19.63 | 0.9762 |
| typing | 0.5 | 0.05 | 86.2 | 30% | 26.65 | 15.42 | 0.9481 |
| scroll | 1.0 | 2.09 | 225.7 | 100% | 47.16 | 36.78 | 0.9949 |
| scroll | 0.75 | 1.53 | 123.3 | 69% | 33.95 | 21.09 | 0.9809 |
| scroll | 0.5 | 0.71 | 62.4 | 33% | 30.17 | 17.29 | 0.9574 |
| drag | 1.0 | 0.27 | 190.8 | 100% | 50.21 | 40.5 | 0.9970 |
| drag | 0.75 | 22.25 | 112.6 | 2828% | 31.6 | 18.37 | 0.9792 |
| drag | 0.5 | 5.73 | 54.5 | 738% | 28.11 | 14.83 | 0.9630 |
| video | 1.0 | 15.04 | 280.6 | 100% | 39.34 | 36.11 | 0.8956 |
| video | 0.75 | 4.56 | 62.5 | 30% | 39.08 | 26.21 | 0.8919 |
| video | 0.5 | 1.96 | 28.4 | 13% | 38.79 | 23.31 | 0.8904 |

Frame-rate cap (x265 ultrafast, constant QP 24, 1440p). Quality is measured as shown: every 60 Hz source frame against the newest decoded frame, so a lower rate also scores the staleness (judder) of held frames, not blur:

| clip | fps | Mbps (after 1st frame) | vs 60 fps | PSNR-Y as shown | text PSNR as shown |
|---|---|---|---|---|---|
| idle | 60 | 0.08 | 100% | 47.75 | 40.32 |
| idle | 30 | 0.04 | 49% | 47.75 | 40.32 |
| idle | 15 | 0.02 | 25% | 47.75 | 40.32 |
| typing | 60 | 0.10 | 100% | 48.43 | 40.4 |
| typing | 30 | 0.06 | 59% | 48.35 | 40.28 |
| typing | 15 | 0.04 | 39% | 48.13 | 39.95 |
| scroll | 60 | 2.09 | 100% | 47.16 | 36.78 |
| scroll | 30 | 1.74 | 83% | 26.47 | 15.82 |
| scroll | 15 | 20.73 | 991% | 25.21 | 14.29 |
| drag | 60 | 0.27 | 100% | 50.21 | 40.5 |
| drag | 30 | 0.27 | 97% | 23.67 | 11.96 |
| drag | 15 | 0.47 | 173% | 21.11 | 10.47 |
| video | 60 | 15.04 | 100% | 39.34 | 36.11 |
| video | 30 | 8.02 | 53% | 34.8 | 16.96 |
| video | 15 | 4.26 | 28% | 30.54 | 15.25 |

<!-- idle -->
Frames identical to the previous one, and what x265 spent on them anyway (a capture that only delivers changed frames, as ScreenCaptureKit and PipeWire do, sends 0 bytes for them):

| clip (1440p) | unchanged frames | ABR 30: KB on unchanged | share of ABR 30 bytes | CRF 22: KB on unchanged | share of CRF 22 bytes |
|---|---|---|---|---|---|
| idle | 179/180 | 1034.8 | 82% | 71.6 | 15% |
| typing | 152/180 | 826.2 | 76% | 59.1 | 14% |
| scroll | 0/180 | 0.0 | 0% | 0.0 | 0% |
| drag | 0/180 | 0.0 | 0% | 0.0 | 0% |
| video | 0/180 | 0.0 | 0% | 0.0 | 0% |

<!-- hybrid -->
| clip | codec | Mbps (after 1st frame) | 1st frame KB | p95 KB | max KB | zero-byte frames | PSNR-Y | text PSNR | SSIM-Y |
|---|---|---|---|---|---|---|---|---|---|
| idle 1440 | HEVC ABR 30 (proxy) | 2.84 | 225.4 | 44.0 | 149.5 | - | 55.92 | 49.2 | 0.9988 |
| idle 1440 | HEVC CRF 22 | 0.20 | 403.2 | 0.2 | 24.1 | - | 50.67 | 43.74 | 0.9970 |
| idle 1440 | tile codec, lossless + motion | 0.00 | 437.2 | 0.0 | 0.0 | 179/179 | 99.0 | 99.0 | 1.0000 |
| idle 1440 | tile codec hybrid (T=1 bpp) | 0.74 | 530.1 | 0.0 | 95.8 | 176/179 | 64.52 | 56.93 | 0.9999 |
| typing 1440 | HEVC ABR 30 (proxy) | 2.41 | 208.5 | 32.5 | 129.1 | - | 57.31 | 50.22 | 0.9990 |
| typing 1440 | HEVC CRF 22 | 0.20 | 342.1 | 0.7 | 17.7 | - | 51.33 | 43.82 | 0.9975 |
| typing 1440 | tile codec, lossless + motion | 0.01 | 389.9 | 0.2 | 0.3 | 152/179 | 99.0 | 99.0 | 1.0000 |
| typing 1440 | tile codec hybrid (T=1 bpp) | 0.62 | 472.5 | 0.2 | 95.9 | 149/179 | 65.54 | 57.29 | 0.9999 |
| scroll 1440 | HEVC ABR 30 (proxy) | 7.14 | 162.9 | 29.7 | 69.2 | - | 60.06 | 50.34 | 0.9995 |
| scroll 1440 | HEVC CRF 22 | 2.26 | 253.0 | 6.6 | 8.0 | - | 49.04 | 38.83 | 0.9965 |
| scroll 1440 | tile codec, lossless + motion | 4.84 | 212.9 | 12.2 | 13.9 | 0/179 | 99.0 | 99.0 | 1.0000 |
| scroll 1440 | tile codec hybrid (T=1 bpp) | 5.05 | 265.8 | 12.7 | 13.6 | 0/179 | 51.52 | 40.95 | 0.9982 |
| drag 1440 | HEVC ABR 30 (proxy) | 6.26 | 138.0 | 26.5 | 121.9 | - | 59.21 | 51.63 | 0.9992 |
| drag 1440 | HEVC CRF 22 | 0.61 | 209.8 | 2.3 | 7.5 | - | 53.44 | 44.68 | 0.9981 |
| drag 1440 | tile codec, lossless + motion | 10.54 | 418.8 | 28.1 | 32.4 | 0/179 | 99.0 | 99.0 | 1.0000 |
| drag 1440 | tile codec hybrid (T=1 bpp) | 11.66 | 427.1 | 29.8 | 85.1 | 0/179 | 53.61 | 43.0 | 0.9990 |
| video 1440 | HEVC ABR 30 (proxy) | 29.81 | 64.1 | 93.4 | 185.8 | - | 39.55 | 36.9 | 0.8991 |
| video 1440 | HEVC CRF 22 | 3.74 | 440.9 | 9.5 | 10.1 | - | 39.19 | 34.29 | 0.8951 |
| video 1440 | tile codec, lossless + motion | 1107.41 | 2267.1 | 2262.0 | 2266.5 | 0/179 | 99.0 | 99.0 | 1.0000 |
| video 1440 | tile codec hybrid (T=1 bpp) | 4.22 | 442.2 | 10.6 | 11.1 | 0/179 | 39.19 | 34.39 | 0.8951 |
| idle 1080 | HEVC ABR 30 (proxy) | 1.48 | 187.1 | 23.9 | 87.6 | - | 58.54 | 53.11 | 0.9992 |
| idle 1080 | HEVC CRF 22 | 0.13 | 253.5 | 0.1 | 15.9 | - | 50.42 | 43.99 | 0.9973 |
| idle 1080 | tile codec, lossless + motion | 0.00 | 289.7 | 0.0 | 0.0 | 179/179 | 99.0 | 99.0 | 1.0000 |
| idle 1080 | tile codec hybrid (T=1 bpp) | 0.60 | 306.4 | 0.0 | 95.9 | 176/179 | 64.28 | 57.29 | 0.9999 |
| typing 1080 | HEVC ABR 30 (proxy) | 1.26 | 167.9 | 22.1 | 65.4 | - | 59.55 | 53.89 | 0.9994 |
| typing 1080 | HEVC CRF 22 | 0.14 | 213.4 | 0.5 | 13.5 | - | 51.16 | 44.15 | 0.9978 |
| typing 1080 | tile codec, lossless + motion | 0.01 | 259.1 | 0.2 | 0.2 | 152/179 | 99.0 | 99.0 | 1.0000 |
| typing 1080 | tile codec hybrid (T=1 bpp) | 0.52 | 269.0 | 0.2 | 95.3 | 150/179 | 65.2 | 57.53 | 0.9999 |
| scroll 1080 | HEVC ABR 30 (proxy) | 20.16 | 131.6 | 47.7 | 54.7 | - | 63.88 | 54.18 | 0.9999 |
| scroll 1080 | HEVC CRF 22 | 2.43 | 155.3 | 7.0 | 8.4 | - | 49.71 | 39.95 | 0.9975 |
| scroll 1080 | tile codec, lossless + motion | 21.63 | 136.5 | 46.6 | 47.9 | 0/179 | 99.0 | 99.0 | 1.0000 |
| scroll 1080 | tile codec hybrid (T=1 bpp) | 26.25 | 166.7 | 55.9 | 57.3 | 0/179 | 51.1 | 41.3 | 0.9982 |
| drag 1080 | HEVC ABR 30 (proxy) | 4.40 | 111.5 | 10.6 | 86.7 | - | 60.08 | 54.9 | 0.9992 |
| drag 1080 | HEVC CRF 22 | 0.45 | 134.5 | 1.6 | 4.8 | - | 52.92 | 44.84 | 0.9979 |
| drag 1080 | tile codec, lossless + motion | 8.65 | 295.6 | 23.7 | 25.5 | 0/179 | 99.0 | 99.0 | 1.0000 |
| drag 1080 | tile codec hybrid (T=1 bpp) | 7.52 | 209.9 | 22.9 | 111.3 | 0/179 | 53.13 | 43.0 | 0.9991 |
| video 1080 | HEVC ABR 30 (proxy) | 29.43 | 168.7 | 65.5 | 127.1 | - | 39.7 | 37.35 | 0.9067 |
| video 1080 | HEVC CRF 22 | 2.81 | 259.8 | 7.1 | 7.6 | - | 39.01 | 33.58 | 0.8943 |
| video 1080 | tile codec, lossless + motion | 627.70 | 1289.1 | 1287.0 | 1289.3 | 0/179 | 99.0 | 99.0 | 1.0000 |
| video 1080 | tile codec hybrid (T=1 bpp) | 2.81 | 259.8 | 7.1 | 7.6 | 0/179 | 39.01 | 33.58 | 0.8943 |

Tile decisions over the clip (counts of 64x64 tiles; KB per kind), HEVC layer use, frames bit-exact with the source, Python timing:

| run | tile counts | KB by kind | HEVC layer frames | HEVC layer KB | bit-exact frames | Python enc ms p50 | Python dec ms p50 |
|---|---|---|---|---|---|---|---|
| drag 1080 T=1.0 | {"skip": 73601, "copy": 8237, "copyY": 2298, "intra": 636, "inter": 4496, "lossy": 2532, "refine": 296} | {"copyY": 1176, "intra": 194, "inter": 674, "refine": 157} | 180 | 691.7 | 0 | 208.4 | 1.0 |
| drag 1080 T=inf | {"skip": 73601, "copy": 8237, "copyY": 2298, "intra": 1572, "inter": 6092, "lossy": 0, "refine": 0} | {"copyY": 809, "intra": 1102, "inter": 1480, "refine": 0} | 0 | 0.0 | 180 | 215.5 | 1.19 |
| drag 1440 T=1.0 | {"skip": 135651, "copy": 14813, "copyY": 4515, "intra": 1857, "inter": 6516, "lossy": 2248, "refine": 198} | {"copyY": 2125, "intra": 514, "inter": 973, "refine": 69} | 180 | 892.6 | 0 | 341.8 | 2.08 |
| drag 1440 T=inf | {"skip": 135651, "copy": 14813, "copyY": 4515, "intra": 2348, "inter": 8273, "lossy": 0, "refine": 0} | {"copyY": 1437, "intra": 1040, "inter": 1679, "refine": 0} | 0 | 0.0 | 180 | 339.3 | 2.13 |
| idle 1080 T=1.0 | {"skip": 91290, "copy": 0, "copyY": 0, "intra": 273, "inter": 0, "lossy": 237, "refine": 237} | {"copyY": 0, "intra": 70, "inter": 0, "refine": 218} | 1 | 235.4 | 172 | 6.1 | 0.0 |
| idle 1080 T=inf | {"skip": 91290, "copy": 0, "copyY": 0, "intra": 510, "inter": 0, "lossy": 0, "refine": 0} | {"copyY": 0, "intra": 289, "inter": 0, "refine": 0} | 0 | 0.0 | 180 | 7.2 | 0.0 |
| idle 1440 T=1.0 | {"skip": 164680, "copy": 0, "copyY": 0, "intra": 650, "inter": 0, "lossy": 270, "refine": 270} | {"copyY": 0, "intra": 166, "inter": 0, "refine": 270} | 1 | 363.5 | 172 | 9.7 | 0.0 |
| idle 1440 T=inf | {"skip": 164680, "copy": 0, "copyY": 0, "intra": 920, "inter": 0, "lossy": 0, "refine": 0} | {"copyY": 0, "intra": 437, "inter": 0, "refine": 0} | 0 | 0.0 | 180 | 12.0 | 0.0 |
| scroll 1080 T=1.0 | {"skip": 71488, "copy": 863, "copyY": 16634, "intra": 726, "inter": 134, "lossy": 1955, "refine": 75} | {"copyY": 8118, "intra": 105, "inter": 33, "refine": 2} | 180 | 1378.1 | 0 | 279.4 | 1.22 |
| scroll 1080 T=inf | {"skip": 71488, "copy": 863, "copyY": 16634, "intra": 1731, "inter": 1084, "lossy": 0, "refine": 0} | {"copyY": 5731, "intra": 1409, "inter": 784, "refine": 0} | 0 | 0.0 | 180 | 254.1 | 1.15 |
| scroll 1440 T=1.0 | {"skip": 129931, "copy": 31873, "copyY": 0, "intra": 1424, "inter": 328, "lossy": 2044, "refine": 154} | {"copyY": 0, "intra": 212, "inter": 93, "refine": 4} | 180 | 1633.1 | 0 | 411.6 | 2.54 |
| scroll 1440 T=inf | {"skip": 129931, "copy": 31873, "copyY": 0, "intra": 2364, "inter": 1432, "lossy": 0, "refine": 0} | {"copyY": 0, "intra": 1101, "inter": 715, "refine": 0} | 0 | 0.0 | 180 | 316.1 | 2.45 |
| typing 1080 T=1.0 | {"skip": 91260, "copy": 0, "copyY": 0, "intra": 297, "inter": 30, "lossy": 213, "refine": 213} | {"copyY": 0, "intra": 72, "inter": 3, "refine": 186} | 1 | 196.2 | 173 | 6.9 | 0.0 |
| typing 1080 T=inf | {"skip": 91260, "copy": 0, "copyY": 0, "intra": 510, "inter": 30, "lossy": 0, "refine": 0} | {"copyY": 0, "intra": 259, "inter": 3, "refine": 0} | 0 | 0.0 | 180 | 3.9 | 0.0 |
| typing 1440 T=1.0 | {"skip": 164648, "copy": 0, "copyY": 0, "intra": 693, "inter": 32, "lossy": 227, "refine": 227} | {"copyY": 0, "intra": 168, "inter": 3, "refine": 221} | 1 | 304.0 | 172 | 18.3 | 0.01 |
| typing 1440 T=inf | {"skip": 164648, "copy": 0, "copyY": 0, "intra": 920, "inter": 32, "lossy": 0, "refine": 0} | {"copyY": 0, "intra": 389, "inter": 3, "refine": 0} | 0 | 0.0 | 180 | 18.6 | 0.0 |
| video 1080 T=1.0 | {"skip": 0, "copy": 0, "copyY": 0, "intra": 0, "inter": 0, "lossy": 91800, "refine": 0} | {"copyY": 0, "intra": 0, "inter": 0, "refine": 0} | 180 | 1282.1 | 0 | 351.5 | 4.14 |
| video 1080 T=inf | {"skip": 0, "copy": 0, "copyY": 0, "intra": 88312, "inter": 3488, "lossy": 0, "refine": 0} | {"copyY": 0, "intra": 221411, "inter": 8469, "refine": 0} | 0 | 0.0 | 180 | 364.6 | 7.06 |
| video 1440 T=1.0 | {"skip": 0, "copy": 0, "copyY": 0, "intra": 0, "inter": 0, "lossy": 165600, "refine": 0} | {"copyY": 0, "intra": 0, "inter": 0, "refine": 0} | 180 | 1975.8 | 0 | 459.1 | 17.93 |
| video 1440 T=inf | {"skip": 0, "copy": 0, "copyY": 0, "intra": 159842, "inter": 5758, "lossy": 0, "refine": 0} | {"copyY": 0, "intra": 391657, "inter": 13897, "refine": 0} | 0 | 0.0 | 180 | 458.1 | 19.85 |

<!-- native -->
| 1440p frame pair | skip tiles | copy tiles | lossless tiles | frame KB | C encode ms (1 thread) | C decode ms (1 thread) | motion search ms (numpy FFT) | decoded bit-exact |
|---|---|---|---|---|---|---|---|---|
| typing_one_key | 878 | 0 | 2 | 1.0 | 0.97 | 0.45 | 3.5 | True |
| scroll | 696 | 176 | 8 | 8.3 | 1.99 | 1.3 | 19.8 | True |
| drag | 749 | 98 | 33 | 17.8 | 2.14 | 1.43 | 34.7 | True |
| video | 0 | 0 | 880 | 2194.7 | 39.54 | 44.21 | 51.8 | True |
| first_frame | 0 | 0 | 880 | 426.7 | 17.11 | 19.32 | 0.0 | True |

<!-- serial -->
Wire time of one frame (x265 ABR 30 proxy, 1440p), including 6.2% UDP/IP/Ethernet overhead per 1200-byte chunk:

| clip | frame | KB | ms at 100 Mbit/s | ms at 1 Gbit/s |
|---|---|---|---|---|
| idle | key | 225.4 | 19.62 | 1.96 |
| idle | p50 | 0.2 | 0.02 | 0.00 |
| idle | p95 | 44.0 | 3.83 | 0.38 |
| idle | max P | 149.5 | 13.01 | 1.30 |
| typing | key | 208.5 | 18.14 | 1.81 |
| typing | p50 | 0.2 | 0.02 | 0.00 |
| typing | p95 | 32.5 | 2.83 | 0.28 |
| typing | max P | 129.1 | 11.24 | 1.12 |
| scroll | key | 162.9 | 14.18 | 1.42 |
| scroll | p50 | 12.6 | 1.10 | 0.11 |
| scroll | p95 | 29.7 | 2.59 | 0.26 |
| scroll | max P | 69.2 | 6.02 | 0.60 |
| drag | key | 138.0 | 12.01 | 1.20 |
| drag | p50 | 10.5 | 0.92 | 0.09 |
| drag | p95 | 26.5 | 2.31 | 0.23 |
| drag | max P | 121.9 | 10.61 | 1.06 |
| video | key | 64.1 | 5.58 | 0.56 |
| video | p50 | 51.5 | 4.48 | 0.45 |
| video | p95 | 93.4 | 8.13 | 0.81 |
| video | max P | 185.8 | 16.17 | 1.62 |

