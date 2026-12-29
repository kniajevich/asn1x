cmake_minimum_required(VERSION 3.16)
project(asn1x_c99_example LANGUAGES C)

set(CMAKE_C_STANDARD 99)
set(CMAKE_C_STANDARD_REQUIRED ON)
set(CMAKE_C_EXTENSIONS OFF)

set(ASN1X_ROOT "${CMAKE_CURRENT_SOURCE_DIR}/../..")
set(ASN1X_BIN "${ASN1X_ROOT}/target/release/asn1-cli" CACHE FILEPATH "Path to asn1-cli binary")
set(ASN1X_SPEC "${ASN1X_ROOT}/tests/fixtures/bundle11_etsi_3gpp_smoke.asn" CACHE FILEPATH "Primary ASN.1 spec")
set(ASN1X_INCLUDE_DIR "${ASN1X_ROOT}/tests/fixtures" CACHE PATH "Directory with imported ASN.1 modules")
set(ASN1X_ROOT_MODULE "ETSI-ITS-Smoke" CACHE STRING "Root ASN.1 module name")

set(GEN_DIR "${CMAKE_CURRENT_BINARY_DIR}/generated")
file(MAKE_DIRECTORY "${GEN_DIR}")

set(GEN_PER_H "${GEN_DIR}/etsi_per.h")
set(GEN_OER_H "${GEN_DIR}/etsi_oer.h")

add_custom_command(
    OUTPUT "${GEN_PER_H}"
    COMMAND "${ASN1X_BIN}" gen-c "${ASN1X_SPEC}" -I "${ASN1X_INCLUDE_DIR}" --root "${ASN1X_ROOT_MODULE}" > "${GEN_PER_H}"
    DEPENDS "${ASN1X_SPEC}"
    COMMENT "Generating zero-alloc ISO C99 UPER/APER codec header"
)

add_custom_command(
    OUTPUT "${GEN_OER_H}"
    COMMAND "${ASN1X_BIN}" gen-c-oer "${ASN1X_SPEC}" -I "${ASN1X_INCLUDE_DIR}" --root "${ASN1X_ROOT_MODULE}" > "${GEN_OER_H}"
    DEPENDS "${ASN1X_SPEC}"
    COMMENT "Generating zero-alloc ISO C99 COER codec header"
)

add_custom_target(asn1x_generated DEPENDS "${GEN_PER_H}" "${GEN_OER_H}")

add_library(asn1x_runtime INTERFACE)
target_include_directories(asn1x_runtime INTERFACE
    "${GEN_DIR}"
    "${ASN1X_ROOT}/runtime/c"
)
target_compile_options(asn1x_runtime INTERFACE
    -Wall -Wextra -Werror -pedantic
)
