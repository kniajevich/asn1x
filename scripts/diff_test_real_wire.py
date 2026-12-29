#!/usr/bin/env python3
"""Live wire-level differential test against pycrate on unmodified ETSI CAM & DENM specs."""

import importlib.util
import pathlib
import subprocess
import sys
import tempfile

from pycrate_asn1c.asnproc import GLOBAL, PycrateGenerator, compile_text, generate_modules

ROOT = pathlib.Path(__file__).resolve().parent.parent
VANETZA_REPO = "https://github.com/riebl/vanetza.git"
C_INC_PER = next(ROOT.rglob("asn1x_per.h")).parent
C_INC_OER = next(ROOT.rglob("asn1x_oer.h")).parent
CLI = None


def run(cmd, cwd=None, check=True):
    res = subprocess.run(cmd, cwd=cwd, text=True, capture_output=True)
    if check and res.returncode != 0:
        print(f"COMMAND FAILED: {' '.join(map(str, cmd))}", file=sys.stderr)
        print("STDOUT:", res.stdout[:4000], file=sys.stderr)
        print("STDERR:", res.stderr[:4000], file=sys.stderr)
        sys.exit(1)
    return res


def fetch_etsi_r1(dst_repo: pathlib.Path):
    subprocess.check_call(
        ["git", "clone", "--quiet", "--depth", "1", "--filter=blob:none", "--no-checkout", VANETZA_REPO, str(dst_repo)]
    )
    rels = [
        "asn1/TS102894-2v131-CDD.asn",
        "asn1/EN302637-2v141-CAM.asn",
        "asn1/EN302637-3v131-DENM.asn",
    ]
    subprocess.check_call(["git", "checkout", "--quiet", "HEAD", "--"] + rels, cwd=dst_repo)
    return dst_repo / rels[0], dst_repo / rels[1], dst_repo / rels[2]


def compile_pycrate(paths, out_py):
    GLOBAL.clear()
    texts = [p.read_bytes().decode("latin-1") for p in paths]
    compile_text(texts)
    generate_modules(PycrateGenerator, str(out_py))
    spec = importlib.util.spec_from_file_location(out_py.stem, out_py)
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


def enc_py(mod, tname, val, rule):
    obj = getattr(mod, tname)
    obj.set_val(val)
    if rule == "uper":
        return obj.to_uper().hex().upper()
    if rule == "aper":
        return obj.to_aper().hex().upper()
    return obj.to_coer().hex().upper()


def c_hex_arr(h: str) -> str:
    return ", ".join(f"0x{b:02X}U" for b in bytes.fromhex(h))


def compile_and_run_c(td: pathlib.Path, stem: str, c_src: str) -> None:
    c_file = td / f"{stem}.c"
    c_bin = td / stem
    c_file.write_text(c_src)
    cres = subprocess.run(
        ["cc", "-std=c99", "-Wall", "-Wextra", "-Werror", "-pedantic", "-fsanitize=address,undefined", f"-I{td}", f"-I{C_INC_PER}", f"-I{C_INC_OER}", str(c_file), "-o", str(c_bin)],
        text=True,
        capture_output=True,
    )
    if cres.returncode != 0:
        print(f"C99 {stem} COMPILE FAILED:", file=sys.stderr)
        print(cres.stderr[:4000], file=sys.stderr)
        sys.exit(1)
    runc = run([str(c_bin)])
    print(runc.stdout.strip(), flush=True)


def main() -> int:
    global CLI
    run(["cargo", "build", "-p", "asn1-cli", "--quiet"], cwd=ROOT)
    CLI = ROOT / "target" / "debug" / "asn1-cli"

    with tempfile.TemporaryDirectory() as td:
        td = pathlib.Path(td)
        cdd_p, cam_p, denm_p = fetch_etsi_r1(td / "vanetza")

        rs_cam_per = run([str(CLI), "gen", str(cam_p), str(cdd_p), "--root", "CAM-PDU-Descriptions"]).stdout
        rs_cam_oer = run([str(CLI), "gen-oer", str(cam_p), str(cdd_p), "--root", "CAM-PDU-Descriptions"]).stdout
        c_cam_per = run([str(CLI), "gen-c", str(cam_p), str(cdd_p), "--root", "CAM-PDU-Descriptions"]).stdout
        c_cam_oer = run([str(CLI), "gen-c-oer", str(cam_p), str(cdd_p), "--root", "CAM-PDU-Descriptions"]).stdout

        rs_denm_per = run([str(CLI), "gen", str(denm_p), str(cdd_p), "--root", "DENM-PDU-Descriptions"]).stdout
        rs_denm_oer = run([str(CLI), "gen-oer", str(denm_p), str(cdd_p), "--root", "DENM-PDU-Descriptions"]).stdout
        c_denm_per = run([str(CLI), "gen-c", str(denm_p), str(cdd_p), "--root", "DENM-PDU-Descriptions"]).stdout
        c_denm_oer = run([str(CLI), "gen-c-oer", str(denm_p), str(cdd_p), "--root", "DENM-PDU-Descriptions"]).stdout

        py_cam = compile_pycrate([cdd_p, cam_p], td / "py_cam.py").CAM_PDU_Descriptions
        py_denm = compile_pycrate([cdd_p, denm_p], td / "py_denm.py").DENM_PDU_Descriptions

        cam_val = lambda: {
            "header": {"protocolVersion": 2, "messageID": 2, "stationID": 123456},
            "cam": {
                "generationDeltaTime": 5555,
                "camParameters": {
                    "basicContainer": {
                        "stationType": 5,
                        "referencePosition": {
                            "latitude": 523702160,
                            "longitude": 48951680,
                            "positionConfidenceEllipse": {
                                "semiMajorConfidence": 10,
                                "semiMinorConfidence": 5,
                                "semiMajorOrientation": 100,
                            },
                            "altitude": {
                                "altitudeValue": 1000,
                                "altitudeConfidence": "alt-000-01",
                            },
                        },
                    },
                    "highFrequencyContainer": (
                        "basicVehicleContainerHighFrequency",
                        {
                            "heading": {"headingValue": 1800, "headingConfidence": 1},
                            "speed": {"speedValue": 500, "speedConfidence": 1},
                            "driveDirection": "forward",
                            "vehicleLength": {
                                "vehicleLengthValue": 45,
                                "vehicleLengthConfidenceIndication": "noTrailerPresent",
                            },
                            "vehicleWidth": 18,
                            "longitudinalAcceleration": {
                                "longitudinalAccelerationValue": 0,
                                "longitudinalAccelerationConfidence": 1,
                            },
                            "curvature": {"curvatureValue": 0, "curvatureConfidence": "onePerMeter-0-00002"},
                            "curvatureCalculationMode": "yawRateUsed",
                            "yawRate": {"yawRateValue": 0, "yawRateConfidence": "degSec-000-01"},
                            "accelerationControl": (0b1010000, 7),
                        },
                    ),
                },
            },
        }

        denm_val = lambda: {
            "header": {"protocolVersion": 2, "messageID": 1, "stationID": 42},
            "denm": {
                "management": {
                    "actionID": {
                        "originatingStationID": 42,
                        "sequenceNumber": 1,
                    },
                    "detectionTime": 1000000,
                    "referenceTime": 1000005,
                    "eventPosition": {
                        "latitude": -100,
                        "longitude": 200,
                        "positionConfidenceEllipse": {
                            "semiMajorConfidence": 10,
                            "semiMinorConfidence": 10,
                            "semiMajorOrientation": 0,
                        },
                        "altitude": {
                            "altitudeValue": 500,
                            "altitudeConfidence": "alt-000-02",
                        },
                    },
                    "validityDuration": 1200,
                    "stationType": 5,
                },
                "situation": {
                    "informationQuality": 3,
                    "eventType": {"causeCode": 3, "subCauseCode": 1},
                },
            },
        }

        vecs = {
            "cam_uper": enc_py(py_cam, "CAM", cam_val(), "uper"),
            "cam_aper": enc_py(py_cam, "CAM", cam_val(), "aper"),
            "cam_coer": enc_py(py_cam, "CAM", cam_val(), "coer"),
            "denm_uper": enc_py(py_denm, "DENM", denm_val(), "uper"),
            "denm_aper": enc_py(py_denm, "DENM", denm_val(), "aper"),
            "denm_coer": enc_py(py_denm, "DENM", denm_val(), "coer"),
        }
        for k, v in vecs.items():
            print(f"pycrate {k} ({len(v) // 2} B): {v}", flush=True)

        rdir = td / "rs_wire"
        (rdir / "src").mkdir(parents=True)
        (rdir / "Cargo.toml").write_text(
            '[package]\nname = "real_wire"\nversion = "0.1.0"\nedition = "2021"\n'
            f'[dependencies]\nasn1-codec-core = {{ path = "{ROOT / "crates" / "asn1-codec-core"}" }}\n'
            f'asn1-oer = {{ path = "{ROOT / "crates" / "asn1-oer"}" }}\n'
        )
        (rdir / "src" / "cam_per.rs").write_text(rs_cam_per)
        (rdir / "src" / "cam_oer.rs").write_text(rs_cam_oer)
        (rdir / "src" / "denm_per.rs").write_text(rs_denm_per)
        (rdir / "src" / "denm_oer.rs").write_text(rs_denm_oer)

        rs_main = f'''mod cam_per; mod cam_oer; mod denm_per; mod denm_oer;
use asn1_codec_core::{{BitReader, BitWriter, EncodingRule}};
use asn1_oer::{{OerReader, OerWriter}};
fn hex(b: &[u8]) -> String {{ b.iter().map(|x| format!("{{x:02X}}")).collect() }}
fn unhex(s: &str) -> Vec<u8> {{ (0..s.len()).step_by(2).map(|i| u8::from_str_radix(&s[i..i+2], 16).unwrap()).collect() }}
fn chk_per<T: std::fmt::Debug + PartialEq>(name: &str, v: &T, exp: &str, rule: EncodingRule, enc: fn(&T, &mut BitWriter<'_>, EncodingRule) -> Result<(), asn1_codec_core::CodecError>, dec: fn(&mut BitReader<'_>, EncodingRule) -> Result<T, asn1_codec_core::CodecError>) {{
    let mut buf = vec![0u8; 4096]; let mut w = BitWriter::new(&mut buf); enc(v, &mut w, rule).unwrap(); let got = hex(w.finish().unwrap());
    assert_eq!(got, exp, "{{name}} encode mismatch");
    let raw = unhex(exp); let mut r = BitReader::new(&raw); let d = dec(&mut r, rule).unwrap(); assert_eq!(&d, v, "{{name}} decode mismatch");
    println!("Rust {{name}}: PASS ({{}} B)", raw.len());
}}
fn chk_oer<T: std::fmt::Debug + PartialEq>(name: &str, v: &T, exp: &str, enc: fn(&T, &mut OerWriter<'_>) -> Result<(), asn1_oer::OerError>, dec: fn(&mut OerReader<'_>) -> Result<T, asn1_oer::OerError>) {{
    let mut buf = vec![0u8; 4096]; let mut w = OerWriter::new(&mut buf); enc(v, &mut w).unwrap(); let got = hex(w.finish());
    assert_eq!(got, exp, "{{name}} oer encode mismatch");
    let raw = unhex(exp); let mut r = OerReader::new(&raw); let d = dec(&mut r).unwrap(); assert_eq!(&d, v, "{{name}} oer decode mismatch");
    println!("Rust {{name}}: PASS ({{}} B)", raw.len());
}}
fn main() {{
    let cam = cam_per::CAM {{
        header: cam_per::ItsPduHeader {{ protocol_version: 2, message_i_d: 2, station_i_d: cam_per::StationID(123456) }},
        cam: cam_per::CoopAwareness {{
            generation_delta_time: cam_per::GenerationDeltaTime(5555),
            cam_parameters: cam_per::CamParameters {{
                basic_container: cam_per::BasicContainer {{
                    station_type: cam_per::StationType(5),
                    reference_position: cam_per::ReferencePosition {{
                        latitude: cam_per::Latitude(523702160),
                        longitude: cam_per::Longitude(48951680),
                        position_confidence_ellipse: cam_per::PosConfidenceEllipse {{
                            semi_major_confidence: cam_per::SemiAxisLength(10),
                            semi_minor_confidence: cam_per::SemiAxisLength(5),
                            semi_major_orientation: cam_per::HeadingValue(100),
                        }},
                        altitude: cam_per::Altitude {{
                            altitude_value: cam_per::AltitudeValue(1000),
                            altitude_confidence: cam_per::AltitudeConfidence::Alt00001,
                        }},
                    }},
                }},
                high_frequency_container: cam_per::HighFrequencyContainer::BasicVehicleContainerHighFrequency(
                    cam_per::BasicVehicleContainerHighFrequency {{
                        heading: cam_per::Heading {{ heading_value: cam_per::HeadingValue(1800), heading_confidence: cam_per::HeadingConfidence(1) }},
                        speed: cam_per::Speed {{ speed_value: cam_per::SpeedValue(500), speed_confidence: cam_per::SpeedConfidence(1) }},
                        drive_direction: cam_per::DriveDirection::Forward,
                        vehicle_length: cam_per::VehicleLength {{ vehicle_length_value: cam_per::VehicleLengthValue(45), vehicle_length_confidence_indication: cam_per::VehicleLengthConfidenceIndication::NoTrailerPresent }},
                        vehicle_width: cam_per::VehicleWidth(18),
                        longitudinal_acceleration: cam_per::LongitudinalAcceleration {{ longitudinal_acceleration_value: cam_per::LongitudinalAccelerationValue(0), longitudinal_acceleration_confidence: cam_per::AccelerationConfidence(1) }},
                        curvature: cam_per::Curvature {{ curvature_value: cam_per::CurvatureValue(0), curvature_confidence: cam_per::CurvatureConfidence::OnePerMeter000002 }},
                        curvature_calculation_mode: cam_per::CurvatureCalculationMode::YawRateUsed,
                        yaw_rate: cam_per::YawRate {{ yaw_rate_value: cam_per::YawRateValue(0), yaw_rate_confidence: cam_per::YawRateConfidence::DegSec00001 }},
                        acceleration_control: Some(cam_per::AccelerationControl((vec![0xA0], 7))),
                        lane_position: None, steering_wheel_angle: None, lateral_acceleration: None, vertical_acceleration: None, performance_class: None, cen_dsrc_tolling_zone: None,
                    }}
                ),
                low_frequency_container: None,
                special_vehicle_container: None,
            }},
        }},
    }};
    chk_per("cam_uper", &cam, "{vecs['cam_uper']}", EncodingRule::Uper, cam_per::CAM::encode, cam_per::CAM::decode);
    chk_per("cam_aper", &cam, "{vecs['cam_aper']}", EncodingRule::Aper, cam_per::CAM::encode, cam_per::CAM::decode);

    let denm = denm_per::DENM {{
        header: denm_per::ItsPduHeader {{ protocol_version: 2, message_i_d: 1, station_i_d: denm_per::StationID(42) }},
        denm: denm_per::DecentralizedEnvironmentalNotificationMessage {{
            management: denm_per::ManagementContainer {{
                action_i_d: denm_per::ActionID {{ originating_station_i_d: denm_per::StationID(42), sequence_number: denm_per::SequenceNumber(1) }},
                detection_time: denm_per::TimestampIts(1000000),
                reference_time: denm_per::TimestampIts(1000005),
                termination: None,
                event_position: denm_per::ReferencePosition {{
                    latitude: denm_per::Latitude(-100),
                    longitude: denm_per::Longitude(200),
                    position_confidence_ellipse: denm_per::PosConfidenceEllipse {{
                        semi_major_confidence: denm_per::SemiAxisLength(10),
                        semi_minor_confidence: denm_per::SemiAxisLength(10),
                        semi_major_orientation: denm_per::HeadingValue(0),
                    }},
                    altitude: denm_per::Altitude {{
                        altitude_value: denm_per::AltitudeValue(500),
                        altitude_confidence: denm_per::AltitudeConfidence::Alt00002,
                    }},
                }},
                relevance_distance: None, relevance_traffic_direction: None, validity_duration: denm_per::ValidityDuration(1200), transmission_interval: None,
                station_type: denm_per::StationType(5),
            }},
            situation: Some(denm_per::SituationContainer {{
                information_quality: denm_per::InformationQuality(3),
                event_type: denm_per::CauseCode {{ cause_code: denm_per::CauseCodeType(3), sub_cause_code: denm_per::SubCauseCodeType(1) }},
                linked_cause: None, event_history: None,
            }}),
            location: None, alacarte: None,
        }},
    }};
    chk_per("denm_uper", &denm, "{vecs['denm_uper']}", EncodingRule::Uper, denm_per::DENM::encode, denm_per::DENM::decode);
    chk_per("denm_aper", &denm, "{vecs['denm_aper']}", EncodingRule::Aper, denm_per::DENM::encode, denm_per::DENM::decode);

    let cam_o = cam_oer::CAM {{
        header: cam_oer::ItsPduHeader {{ protocol_version: 2, message_i_d: 2, station_i_d: cam_oer::StationID(123456) }},
        cam: cam_oer::CoopAwareness {{
            generation_delta_time: cam_oer::GenerationDeltaTime(5555),
            cam_parameters: cam_oer::CamParameters {{
                basic_container: cam_oer::BasicContainer {{
                    station_type: cam_oer::StationType(5),
                    reference_position: cam_oer::ReferencePosition {{
                        latitude: cam_oer::Latitude(523702160),
                        longitude: cam_oer::Longitude(48951680),
                        position_confidence_ellipse: cam_oer::PosConfidenceEllipse {{
                            semi_major_confidence: cam_oer::SemiAxisLength(10),
                            semi_minor_confidence: cam_oer::SemiAxisLength(5),
                            semi_major_orientation: cam_oer::HeadingValue(100),
                        }},
                        altitude: cam_oer::Altitude {{
                            altitude_value: cam_oer::AltitudeValue(1000),
                            altitude_confidence: cam_oer::AltitudeConfidence::Alt00001,
                        }},
                    }},
                }},
                high_frequency_container: cam_oer::HighFrequencyContainer::BasicVehicleContainerHighFrequency(
                    cam_oer::BasicVehicleContainerHighFrequency {{
                        heading: cam_oer::Heading {{ heading_value: cam_oer::HeadingValue(1800), heading_confidence: cam_oer::HeadingConfidence(1) }},
                        speed: cam_oer::Speed {{ speed_value: cam_oer::SpeedValue(500), speed_confidence: cam_oer::SpeedConfidence(1) }},
                        drive_direction: cam_oer::DriveDirection::Forward,
                        vehicle_length: cam_oer::VehicleLength {{ vehicle_length_value: cam_oer::VehicleLengthValue(45), vehicle_length_confidence_indication: cam_oer::VehicleLengthConfidenceIndication::NoTrailerPresent }},
                        vehicle_width: cam_oer::VehicleWidth(18),
                        longitudinal_acceleration: cam_oer::LongitudinalAcceleration {{ longitudinal_acceleration_value: cam_oer::LongitudinalAccelerationValue(0), longitudinal_acceleration_confidence: cam_oer::AccelerationConfidence(1) }},
                        curvature: cam_oer::Curvature {{ curvature_value: cam_oer::CurvatureValue(0), curvature_confidence: cam_oer::CurvatureConfidence::OnePerMeter000002 }},
                        curvature_calculation_mode: cam_oer::CurvatureCalculationMode::YawRateUsed,
                        yaw_rate: cam_oer::YawRate {{ yaw_rate_value: cam_oer::YawRateValue(0), yaw_rate_confidence: cam_oer::YawRateConfidence::DegSec00001 }},
                        acceleration_control: Some(cam_oer::AccelerationControl((vec![0xA0], 7))),
                        lane_position: None, steering_wheel_angle: None, lateral_acceleration: None, vertical_acceleration: None, performance_class: None, cen_dsrc_tolling_zone: None,
                    }}
                ),
                low_frequency_container: None,
                special_vehicle_container: None,
            }},
        }},
    }};
    chk_oer("cam_coer", &cam_o, "{vecs['cam_coer']}", cam_oer::CAM::encode_oer, cam_oer::CAM::decode_oer);

    let denm_o = denm_oer::DENM {{
        header: denm_oer::ItsPduHeader {{ protocol_version: 2, message_i_d: 1, station_i_d: denm_oer::StationID(42) }},
        denm: denm_oer::DecentralizedEnvironmentalNotificationMessage {{
            management: denm_oer::ManagementContainer {{
                action_i_d: denm_oer::ActionID {{ originating_station_i_d: denm_oer::StationID(42), sequence_number: denm_oer::SequenceNumber(1) }},
                detection_time: denm_oer::TimestampIts(1000000),
                reference_time: denm_oer::TimestampIts(1000005),
                termination: None,
                event_position: denm_oer::ReferencePosition {{
                    latitude: denm_oer::Latitude(-100),
                    longitude: denm_oer::Longitude(200),
                    position_confidence_ellipse: denm_oer::PosConfidenceEllipse {{
                        semi_major_confidence: denm_oer::SemiAxisLength(10),
                        semi_minor_confidence: denm_oer::SemiAxisLength(10),
                        semi_major_orientation: denm_oer::HeadingValue(0),
                    }},
                    altitude: denm_oer::Altitude {{
                        altitude_value: denm_oer::AltitudeValue(500),
                        altitude_confidence: denm_oer::AltitudeConfidence::Alt00002,
                    }},
                }},
                relevance_distance: None, relevance_traffic_direction: None, validity_duration: denm_oer::ValidityDuration(1200), transmission_interval: None,
                station_type: denm_oer::StationType(5),
            }},
            situation: Some(denm_oer::SituationContainer {{
                information_quality: denm_oer::InformationQuality(3),
                event_type: denm_oer::CauseCode {{ cause_code: denm_oer::CauseCodeType(3), sub_cause_code: denm_oer::SubCauseCodeType(1) }},
                linked_cause: None, event_history: None,
            }}),
            location: None, alacarte: None,
        }},
    }};
    chk_oer("denm_coer", &denm_o, "{vecs['denm_coer']}", denm_oer::DENM::encode_oer, denm_oer::DENM::decode_oer);
    println!("ALL Rust real ETSI CAM/DENM wire checks PASSED: 6/6");
}}
'''
        (rdir / "src" / "main.rs").write_text(rs_main)
        rres = subprocess.run(["cargo", "run", "--quiet"], cwd=rdir, text=True, capture_output=True)
        if rres.returncode != 0:
            print("RUST REAL WIRE TEST FAILED:", flush=True)
            print(rres.stderr[:5000], flush=True)
            return 1
        print(rres.stdout.strip(), flush=True)

        (td / "cam_per.h").write_text(c_cam_per)
        (td / "cam_oer.h").write_text(c_cam_oer)
        (td / "denm_per.h").write_text(c_denm_per)
        (td / "denm_oer.h").write_text(c_denm_oer)

        ccm_oer_is_struct = (
            "} CurvatureCalculationMode_oer_t;" in c_cam_oer
            and "ext_index" in c_cam_oer.split("} CurvatureCalculationMode_oer_t;")[0][-160:]
        )
        ccm_oer_assign = (
            "    camo.cam.cam_parameters.high_frequency_container.u.basic_vehicle_container_high_frequency.curvature_calculation_mode.tag = CurvatureCalculationMode_OER_YAW_RATE_USED;"
            if ccm_oer_is_struct
            else "    camo.cam.cam_parameters.high_frequency_container.u.basic_vehicle_container_high_frequency.curvature_calculation_mode = CurvatureCalculationMode_OER_YAW_RATE_USED;"
        )

        c_cam = "\n".join([
            '#include <stdint.h>',
            '#include <stdio.h>',
            '#include <string.h>',
            '#include "cam_per.h"',
            '#include "cam_oer.h"',
            'static int fails = 0; static int passed = 0;',
            'static void chk_bytes(const char *nm, const uint8_t *got, size_t glen, const uint8_t *exp, size_t elen) { if (glen != elen || memcmp(got, exp, elen) != 0) { fprintf(stderr, "FAIL %s (len %zu vs %zu)", nm, glen, elen); fputc(10, stderr); fails++; } else { passed++; } }',
            'static void chk_cond(const char *nm, int cond) { if (!cond) { fprintf(stderr, "FAIL %s", nm); fputc(10, stderr); fails++; } else { passed++; } }',
            'int main(void) {',
            '    static uint8_t buf[4096]; size_t len = 0U; asn1x_bitwriter_t w; asn1x_bitreader_t r; asn1x_oer_writer_t ow; asn1x_oer_reader_t orr;',
            '    static CAM_t cam; memset(&cam, 0, sizeof(cam));',
            '    cam.header.protocol_version = 2; cam.header.message_i_d = 2; cam.header.station_i_d = 123456;',
            '    cam.cam.generation_delta_time = 5555;',
            '    cam.cam.cam_parameters.basic_container.station_type = 5;',
            '    cam.cam.cam_parameters.basic_container.reference_position.latitude = 523702160;',
            '    cam.cam.cam_parameters.basic_container.reference_position.longitude = 48951680;',
            '    cam.cam.cam_parameters.basic_container.reference_position.position_confidence_ellipse.semi_major_confidence = 10;',
            '    cam.cam.cam_parameters.basic_container.reference_position.position_confidence_ellipse.semi_minor_confidence = 5;',
            '    cam.cam.cam_parameters.basic_container.reference_position.position_confidence_ellipse.semi_major_orientation = 100;',
            '    cam.cam.cam_parameters.basic_container.reference_position.altitude.altitude_value = 1000;',
            '    cam.cam.cam_parameters.basic_container.reference_position.altitude.altitude_confidence = AltitudeConfidence_ALT_000_01;',
            '    cam.cam.cam_parameters.high_frequency_container.tag = HighFrequencyContainer_BASIC_VEHICLE_CONTAINER_HIGH_FREQUENCY;',
            '    cam.cam.cam_parameters.high_frequency_container.u.basic_vehicle_container_high_frequency.heading.heading_value = 1800;',
            '    cam.cam.cam_parameters.high_frequency_container.u.basic_vehicle_container_high_frequency.heading.heading_confidence = 1;',
            '    cam.cam.cam_parameters.high_frequency_container.u.basic_vehicle_container_high_frequency.speed.speed_value = 500;',
            '    cam.cam.cam_parameters.high_frequency_container.u.basic_vehicle_container_high_frequency.speed.speed_confidence = 1;',
            '    cam.cam.cam_parameters.high_frequency_container.u.basic_vehicle_container_high_frequency.drive_direction = DriveDirection_FORWARD;',
            '    cam.cam.cam_parameters.high_frequency_container.u.basic_vehicle_container_high_frequency.vehicle_length.vehicle_length_value = 45;',
            '    cam.cam.cam_parameters.high_frequency_container.u.basic_vehicle_container_high_frequency.vehicle_length.vehicle_length_confidence_indication = VehicleLengthConfidenceIndication_NO_TRAILER_PRESENT;',
            '    cam.cam.cam_parameters.high_frequency_container.u.basic_vehicle_container_high_frequency.vehicle_width = 18;',
            '    cam.cam.cam_parameters.high_frequency_container.u.basic_vehicle_container_high_frequency.longitudinal_acceleration.longitudinal_acceleration_value = 0;',
            '    cam.cam.cam_parameters.high_frequency_container.u.basic_vehicle_container_high_frequency.longitudinal_acceleration.longitudinal_acceleration_confidence = 1;',
            '    cam.cam.cam_parameters.high_frequency_container.u.basic_vehicle_container_high_frequency.curvature.curvature_value = 0;',
            '    cam.cam.cam_parameters.high_frequency_container.u.basic_vehicle_container_high_frequency.curvature.curvature_confidence = CurvatureConfidence_ONE_PER_METER_0_00002;',
            '    cam.cam.cam_parameters.high_frequency_container.u.basic_vehicle_container_high_frequency.curvature_calculation_mode.tag = CurvatureCalculationMode_YAW_RATE_USED;',
            '    cam.cam.cam_parameters.high_frequency_container.u.basic_vehicle_container_high_frequency.yaw_rate.yaw_rate_value = 0;',
            '    cam.cam.cam_parameters.high_frequency_container.u.basic_vehicle_container_high_frequency.yaw_rate.yaw_rate_confidence = YawRateConfidence_DEG_SEC_000_01;',
            '    cam.cam.cam_parameters.high_frequency_container.u.basic_vehicle_container_high_frequency.has_acceleration_control = true;',
            '    cam.cam.cam_parameters.high_frequency_container.u.basic_vehicle_container_high_frequency.acceleration_control.data[0] = 0xA0U;',
            '    cam.cam.cam_parameters.high_frequency_container.u.basic_vehicle_container_high_frequency.acceleration_control.bit_len = 7U;',
            f'    static const uint8_t e_cu[] = {{ {c_hex_arr(vecs["cam_uper"])} }};',
            f'    static const uint8_t e_ca[] = {{ {c_hex_arr(vecs["cam_aper"])} }};',
            f'    static const uint8_t e_cc[] = {{ {c_hex_arr(vecs["cam_coer"])} }};',
            '    asn1x_bw_init(&w, buf, sizeof(buf)); chk_cond("c_cam_ue", CAM_encode(&cam, &w, ASN1X_UPER) == ASN1X_OK && asn1x_bw_finish(&w, &len) == ASN1X_OK); chk_bytes("c_cam_uper", buf, len, e_cu, sizeof(e_cu));',
            '    static CAM_t cam_d; asn1x_br_init(&r, e_cu, sizeof(e_cu)); chk_cond("c_cam_ud", CAM_decode(&cam_d, &r, ASN1X_UPER) == ASN1X_OK && cam_d.header.station_i_d == 123456 && cam_d.cam.generation_delta_time == 5555);',
            '    asn1x_bw_init(&w, buf, sizeof(buf)); chk_cond("c_cam_ae", CAM_encode(&cam, &w, ASN1X_APER) == ASN1X_OK && asn1x_bw_finish(&w, &len) == ASN1X_OK); chk_bytes("c_cam_aper", buf, len, e_ca, sizeof(e_ca));',
            '    asn1x_br_init(&r, e_ca, sizeof(e_ca)); chk_cond("c_cam_ad", CAM_decode(&cam_d, &r, ASN1X_APER) == ASN1X_OK && cam_d.header.station_i_d == 123456);',
            '    static CAM_oer_t camo; memset(&camo, 0, sizeof(camo));',
            '    camo.header.protocol_version = 2; camo.header.message_i_d = 2; camo.header.station_i_d = 123456;',
            '    camo.cam.generation_delta_time = 5555;',
            '    camo.cam.cam_parameters.basic_container.station_type = 5;',
            '    camo.cam.cam_parameters.basic_container.reference_position.latitude = 523702160;',
            '    camo.cam.cam_parameters.basic_container.reference_position.longitude = 48951680;',
            '    camo.cam.cam_parameters.basic_container.reference_position.position_confidence_ellipse.semi_major_confidence = 10;',
            '    camo.cam.cam_parameters.basic_container.reference_position.position_confidence_ellipse.semi_minor_confidence = 5;',
            '    camo.cam.cam_parameters.basic_container.reference_position.position_confidence_ellipse.semi_major_orientation = 100;',
            '    camo.cam.cam_parameters.basic_container.reference_position.altitude.altitude_value = 1000;',
            '    camo.cam.cam_parameters.basic_container.reference_position.altitude.altitude_confidence = AltitudeConfidence_OER_ALT_000_01;',
            '    camo.cam.cam_parameters.high_frequency_container.tag = HighFrequencyContainer_OER_BASIC_VEHICLE_CONTAINER_HIGH_FREQUENCY;',
            '    camo.cam.cam_parameters.high_frequency_container.u.basic_vehicle_container_high_frequency.heading.heading_value = 1800;',
            '    camo.cam.cam_parameters.high_frequency_container.u.basic_vehicle_container_high_frequency.heading.heading_confidence = 1;',
            '    camo.cam.cam_parameters.high_frequency_container.u.basic_vehicle_container_high_frequency.speed.speed_value = 500;',
            '    camo.cam.cam_parameters.high_frequency_container.u.basic_vehicle_container_high_frequency.speed.speed_confidence = 1;',
            '    camo.cam.cam_parameters.high_frequency_container.u.basic_vehicle_container_high_frequency.drive_direction = DriveDirection_OER_FORWARD;',
            '    camo.cam.cam_parameters.high_frequency_container.u.basic_vehicle_container_high_frequency.vehicle_length.vehicle_length_value = 45;',
            '    camo.cam.cam_parameters.high_frequency_container.u.basic_vehicle_container_high_frequency.vehicle_length.vehicle_length_confidence_indication = VehicleLengthConfidenceIndication_OER_NO_TRAILER_PRESENT;',
            '    camo.cam.cam_parameters.high_frequency_container.u.basic_vehicle_container_high_frequency.vehicle_width = 18;',
            '    camo.cam.cam_parameters.high_frequency_container.u.basic_vehicle_container_high_frequency.longitudinal_acceleration.longitudinal_acceleration_value = 0;',
            '    camo.cam.cam_parameters.high_frequency_container.u.basic_vehicle_container_high_frequency.longitudinal_acceleration.longitudinal_acceleration_confidence = 1;',
            '    camo.cam.cam_parameters.high_frequency_container.u.basic_vehicle_container_high_frequency.curvature.curvature_value = 0;',
            '    camo.cam.cam_parameters.high_frequency_container.u.basic_vehicle_container_high_frequency.curvature.curvature_confidence = CurvatureConfidence_OER_ONE_PER_METER_0_00002;',
            ccm_oer_assign,
            '    camo.cam.cam_parameters.high_frequency_container.u.basic_vehicle_container_high_frequency.yaw_rate.yaw_rate_value = 0;',
            '    camo.cam.cam_parameters.high_frequency_container.u.basic_vehicle_container_high_frequency.yaw_rate.yaw_rate_confidence = YawRateConfidence_OER_DEG_SEC_000_01;',
            '    camo.cam.cam_parameters.high_frequency_container.u.basic_vehicle_container_high_frequency.has_acceleration_control = true;',
            '    camo.cam.cam_parameters.high_frequency_container.u.basic_vehicle_container_high_frequency.acceleration_control.data[0] = 0xA0U;',
            '    camo.cam.cam_parameters.high_frequency_container.u.basic_vehicle_container_high_frequency.acceleration_control.bit_len = 7U;',
            '    asn1x_ow_init(&ow, buf, sizeof(buf)); chk_cond("c_cam_ce", CAM_oer_encode(&camo, &ow) == ASN1X_OER_OK); chk_bytes("c_cam_coer", buf, ow.pos, e_cc, sizeof(e_cc));',
            '    static CAM_oer_t camo_d; asn1x_or_init(&orr, e_cc, sizeof(e_cc)); chk_cond("c_cam_cd", CAM_oer_decode(&camo_d, &orr) == ASN1X_OER_OK && camo_d.header.station_i_d == 123456 && camo_d.cam.generation_delta_time == 5555);',
            '    printf("C99 real ETSI CAM UPER/APER/COER checks PASSED: %d", passed); putchar(10);',
            '    return fails ? 1 : 0;',
            '}',
        ])
        compile_and_run_c(td, "test_cam", c_cam)

        c_denm = "\n".join([
            '#include <stdint.h>',
            '#include <stdio.h>',
            '#include <string.h>',
            '#include "denm_per.h"',
            '#include "denm_oer.h"',
            'static int fails = 0; static int passed = 0;',
            'static void chk_bytes(const char *nm, const uint8_t *got, size_t glen, const uint8_t *exp, size_t elen) { if (glen != elen || memcmp(got, exp, elen) != 0) { fprintf(stderr, "FAIL %s (len %zu vs %zu)", nm, glen, elen); fputc(10, stderr); fails++; } else { passed++; } }',
            'static void chk_cond(const char *nm, int cond) { if (!cond) { fprintf(stderr, "FAIL %s", nm); fputc(10, stderr); fails++; } else { passed++; } }',
            'int main(void) {',
            '    static uint8_t buf[4096]; size_t len = 0U; asn1x_bitwriter_t w; asn1x_bitreader_t r; asn1x_oer_writer_t ow; asn1x_oer_reader_t orr;',
            '    static DENM_t denm; memset(&denm, 0, sizeof(denm));',
            '    denm.header.protocol_version = 2; denm.header.message_i_d = 1; denm.header.station_i_d = 42;',
            '    denm.denm.management.action_i_d.originating_station_i_d = 42; denm.denm.management.action_i_d.sequence_number = 1;',
            '    denm.denm.management.detection_time = 1000000; denm.denm.management.reference_time = 1000005;',
            '    denm.denm.management.event_position.latitude = -100; denm.denm.management.event_position.longitude = 200;',
            '    denm.denm.management.event_position.position_confidence_ellipse.semi_major_confidence = 10;',
            '    denm.denm.management.event_position.position_confidence_ellipse.semi_minor_confidence = 10;',
            '    denm.denm.management.event_position.position_confidence_ellipse.semi_major_orientation = 0;',
            '    denm.denm.management.event_position.altitude.altitude_value = 500;',
            '    denm.denm.management.event_position.altitude.altitude_confidence = AltitudeConfidence_ALT_000_02;',
            '    denm.denm.management.validity_duration = 1200; denm.denm.management.station_type = 5;',
            '    denm.denm.has_situation = true; denm.denm.situation.information_quality = 3; denm.denm.situation.event_type.cause_code = 3; denm.denm.situation.event_type.sub_cause_code = 1;',
            f'    static const uint8_t e_du[] = {{ {c_hex_arr(vecs["denm_uper"])} }};',
            f'    static const uint8_t e_da[] = {{ {c_hex_arr(vecs["denm_aper"])} }};',
            f'    static const uint8_t e_dc[] = {{ {c_hex_arr(vecs["denm_coer"])} }};',
            '    asn1x_bw_init(&w, buf, sizeof(buf)); chk_cond("c_denm_ue", DENM_encode(&denm, &w, ASN1X_UPER) == ASN1X_OK && asn1x_bw_finish(&w, &len) == ASN1X_OK); chk_bytes("c_denm_uper", buf, len, e_du, sizeof(e_du));',
            '    static DENM_t denm_d; asn1x_br_init(&r, e_du, sizeof(e_du)); chk_cond("c_denm_ud", DENM_decode(&denm_d, &r, ASN1X_UPER) == ASN1X_OK && denm_d.header.station_i_d == 42 && denm_d.denm.situation.event_type.cause_code == 3);',
            '    asn1x_bw_init(&w, buf, sizeof(buf)); chk_cond("c_denm_ae", DENM_encode(&denm, &w, ASN1X_APER) == ASN1X_OK && asn1x_bw_finish(&w, &len) == ASN1X_OK); chk_bytes("c_denm_aper", buf, len, e_da, sizeof(e_da));',
            '    asn1x_br_init(&r, e_da, sizeof(e_da)); chk_cond("c_denm_ad", DENM_decode(&denm_d, &r, ASN1X_APER) == ASN1X_OK && denm_d.header.station_i_d == 42);',
            '    static DENM_oer_t denmo; memset(&denmo, 0, sizeof(denmo));',
            '    denmo.header.protocol_version = 2; denmo.header.message_i_d = 1; denmo.header.station_i_d = 42;',
            '    denmo.denm.management.action_i_d.originating_station_i_d = 42; denmo.denm.management.action_i_d.sequence_number = 1;',
            '    denmo.denm.management.detection_time = 1000000; denmo.denm.management.reference_time = 1000005;',
            '    denmo.denm.management.event_position.latitude = -100; denmo.denm.management.event_position.longitude = 200;',
            '    denmo.denm.management.event_position.position_confidence_ellipse.semi_major_confidence = 10;',
            '    denmo.denm.management.event_position.position_confidence_ellipse.semi_minor_confidence = 10;',
            '    denmo.denm.management.event_position.position_confidence_ellipse.semi_major_orientation = 0;',
            '    denmo.denm.management.event_position.altitude.altitude_value = 500;',
            '    denmo.denm.management.event_position.altitude.altitude_confidence = AltitudeConfidence_OER_ALT_000_02;',
            '    denmo.denm.management.validity_duration = 1200; denmo.denm.management.station_type = 5;',
            '    denmo.denm.has_situation = true; denmo.denm.situation.information_quality = 3; denmo.denm.situation.event_type.cause_code = 3; denmo.denm.situation.event_type.sub_cause_code = 1;',
            '    asn1x_ow_init(&ow, buf, sizeof(buf)); chk_cond("c_denm_ce", DENM_oer_encode(&denmo, &ow) == ASN1X_OER_OK); chk_bytes("c_denm_coer", buf, ow.pos, e_dc, sizeof(e_dc));',
            '    static DENM_oer_t denmo_d; asn1x_or_init(&orr, e_dc, sizeof(e_dc)); chk_cond("c_denm_cd", DENM_oer_decode(&denmo_d, &orr) == ASN1X_OER_OK && denmo_d.header.station_i_d == 42 && denmo_d.denm.situation.event_type.cause_code == 3);',
            '    printf("C99 real ETSI DENM UPER/APER/COER checks PASSED: %d", passed); putchar(10);',
            '    return fails ? 1 : 0;',
            '}',
        ])
        compile_and_run_c(td, "test_denm", c_denm)
        print("ALL REAL UNMODIFIED ETSI CAM/DENM WIRE CHECKS PASSED!", flush=True)
        return 0


if __name__ == "__main__":
    sys.exit(main())
