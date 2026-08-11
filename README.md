# PC 엔진 CD 마도물어 I 한글 패처

PC 엔진 CD-ROM²판 **마도물어 I - 불꽃의 꼬마 졸업생** 한글 패치의 Rust 코드베이스입니다. 공개 사본은 비공개 개발 저장소의 `7e9dcbf5c2e69f29f2e7b0e28a4c884866eda550` 시점을 기준으로 합니다.

이 저장소에는 패처 소스와 테스트·예제만 있습니다. 다음 항목은 저작권과 배포 범위 때문에 제공하지 않습니다.

- 원본 BIN/CUE와 추출물, 빌드된 Track 02, BPS 패치
- 대사 JSON, 자막·크레딧 등 대용량 번역 자산
- 한글 폰트, 글리프 슬롯 테이블
- 타이틀·메뉴·자막 보조 그래픽과 그래픽 매니페스트
- 영문판 ROM·패치·추출 자산
- 개발 문서, QA 캡처, 런타임 기록과 중간 산출물

소스에 들어 있는 짧은 고정 문자열·오프셋·검증 상수는 패처 구현의 일부입니다. 대사 등 대용량 자산을 소스에서 따로 배포하지 않는 것이 공개 경계이며, 소스 안의 상수를 하나씩 제거한다는 뜻은 아닙니다.

## 필요한 외부 입력

원본과 아래 자산을 합법적으로 보유하거나 직접 재구성한 사람이 기본 경로에 배치해야 합니다. 이 목록의 파일은 저장소에 포함되지 않습니다.

- 일본판 원본 32트랙 BIN/CUE
  - Track 02 크기: `41,150,592` bytes (raw MODE1/2352)
  - CRC32: `146E1E2B`
  - MD5: `a0819940f217c31439b56393d2c15df5`
  - SHA-256: `6cd2603393679e8a236940853d52db45d689952d88bda3445da9aefe63b38564`
- `assets/translations/scripts/needs_review/*.json` (배포본 입력 37개)
- `assets/translations/subtitles/{intro,preboss,ending}.tsv`
- `assets/translations/credits.txt`
- `assets/korean_slot_table.tsv`
- `assets/fonts/neodgm.ttf`
- `assets/fonts/MaplestoryBold.ttf`
- `assets/fonts/Galmuri9.ttf` (타이틀 부제 코드의 컴파일 시 입력)
- `assets/graphics/title_logo/manifest.json` (타이틀 그래픽 코드의 컴파일 시 입력)
- `local-assets/graphics/`
  - `button_yesno.png`, `button_onoff.png`, `loading.png`
  - `error_accard.png`, `error_clearbak.png`, `error_clearfiles.png`
  - `bayoen.png`, `mrflea.png`, `title_logo_master.png`
  - `dungeon_logo.png`는 선택 사항입니다.
- `local-assets/subtitle-support/{preboss_0,preboss_1,preboss_2,preboss_3,ending_0}.png`

코드가 `include_bytes!`와 `include_str!`로 읽는 입력도 위 경로에 먼저 갖춰야 컴파일됩니다. 공개를 위해 그 호출을 별도 API로 바꾸지는 않았습니다.

## 빌드

Rust stable 툴체인을 설치하고 외부 입력을 갖춘 뒤 실행합니다.

```sh
cargo run --release -- build-rom \
  --cue "/path/to/Madou Monogatari I - Honoo no Sotsuenji (Japan).cue" \
  --include-stages needs_review \
  --track2-only \
  --bps-output "out/Madou Monogatari I - Honoo no Sotsuenji (PC Engine CD) KR v1.0.1.bps"
```

`--track2-only`는 수정된 Track 02와 이를 참조하는 개발용 CUE만 쓰며, 나머지 트랙을 복제하지 않습니다. BPS는 지원되는 원본의 raw MODE1/2352 `(Track 02).bin`에만 적용해야 합니다.

배포본과 동일한 외부 입력 스냅샷을 사용하면 다음 결과가 나옵니다.

- BPS SHA-256: `190df561de8dd38840fe81d9047b78ea5150c398590c2572aa78031ddce8f16f`
- 패치 후 Track 02 SHA-256: `557393a1660dba6b8343a49863b213ecc19d954674dbb24d3846c5c92617bb72`

## 라이선스

이 저장소의 코드에는 [MIT License](LICENSE)가 적용됩니다. 원작 게임, 원본 디스크, 번역·폰트·그래픽 등 외부 입력에는 적용되지 않습니다.
