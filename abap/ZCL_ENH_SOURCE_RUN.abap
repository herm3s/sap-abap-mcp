CLASS zcl_enh_source_run DEFINITION
  PUBLIC
  FINAL
  CREATE PUBLIC.

*----------------------------------------------------------------------*
* Class        : ZCL_ENH_SOURCE_RUN ($TMP - Local Object ONLY)
* Purpose      : Optional SAP ABAP helper for sap-abap-mcp:
*                1) Read / dump customer source-code enhancements (ENHO)
*                2) Update a hook implementation with safety guardrails
*----------------------------------------------------------------------*
* Author       : Chetta.T
* Setup (Manual in SE24):
*   1. Open SE24 -> Create class ZCL_ENH_SOURCE_RUN (Public, Final)
*   2. Assign to package $TMP (Local Object — NEVER transport to QAS/PRD)
*   3. Switch to Source Code-Based mode and paste this entire file
*   4. Save and Activate (Ctrl+F3)
*
* Usage:
*   GET /sap/bc/adt/oo/classrun/ZCL_ENH_SOURCE_RUN  (MCP EnhancementRead)
*----------------------------------------------------------------------*
  PUBLIC SECTION.
    INTERFACES if_oo_adt_classrun.

    CLASS-METHODS dump_all
      IMPORTING
        io_out TYPE REF TO if_oo_adt_intrnl_classrun.

    CLASS-METHODS dump_one
      IMPORTING
        iv_name    TYPE enhname
        iv_package TYPE devclass
        io_out     TYPE REF TO if_oo_adt_intrnl_classrun
      CHANGING
        cv_skipped TYPE i OPTIONAL.

    CLASS-METHODS update_hook_impl
      IMPORTING
        iv_name      TYPE enhname
        iv_full_name TYPE string
        it_source    TYPE rswsourcet
        iv_trkorr    TYPE trkorr OPTIONAL
        iv_dry_run   TYPE abap_bool DEFAULT abap_true
        iv_activate  TYPE abap_bool DEFAULT abap_true
        io_out       TYPE REF TO if_oo_adt_intrnl_classrun.

  PRIVATE SECTION.
    TYPES: BEGIN OF ty_obj,
             obj_name TYPE sobj_name,
             devclass TYPE devclass,
           END OF ty_obj.
ENDCLASS.



CLASS zcl_enh_source_run IMPLEMENTATION.


  METHOD dump_all.
    DATA: lt_objs    TYPE STANDARD TABLE OF ty_obj,
          ls_obj     TYPE ty_obj,
          lv_skipped TYPE i VALUE 0.

    SELECT obj_name devclass FROM tadir
      INTO TABLE lt_objs
      WHERE pgmid    =  'R3TR'
        AND object   =  'ENHO'
        AND delflag  =  space
        AND ( obj_name LIKE 'Z%' OR obj_name LIKE 'Y%' OR obj_name LIKE '/%' )
        AND devclass <> space
        AND devclass NOT LIKE '$%'.
    SORT lt_objs BY obj_name.

    io_out->write_text( |ENHO count: { lines( lt_objs ) }| ).

    LOOP AT lt_objs INTO ls_obj.
      dump_one(
        EXPORTING
          iv_name    = CONV #( ls_obj-obj_name )
          iv_package = ls_obj-devclass
          io_out     = io_out
        CHANGING
          cv_skipped = lv_skipped ).
    ENDLOOP.

    io_out->write_text( |SKIPPED EMPTY: { lv_skipped }| ).
    io_out->write_text( '=== END ===' ).
  ENDMETHOD.


  METHOD dump_one.
    DATA: lr_tool   TYPE REF TO if_enh_tool,
          lr_hook   TYPE REF TO cl_enh_tool_hook_impl,
          lt_impls  TYPE enh_hook_impl_it,
          lv_objnam TYPE trobj_name,
          lv_objtyp TYPE trobjtype,
          lv_main   TYPE eu_aname,
          lv_prog   TYPE progname,
          lv_code   TYPE i,
          lv_text   TYPE string.

    FIELD-SYMBOLS: <ls_impl> TYPE enh_hook_impl,
                   <lv_line> TYPE any.

    TRY.
        lr_tool = cl_enh_factory=>get_enhancement(
                    enhancement_id = iv_name
                    lock           = abap_false ).
        lr_hook ?= lr_tool.        " skip BAdI / non-hook enhancements
      CATCH cx_root.
        RETURN.
    ENDTRY.

    lt_impls = lr_hook->get_hook_impls( version = 'A' ).

    " Skip implementations that contain no real executable/declarative lines.
    LOOP AT lt_impls ASSIGNING <ls_impl>.
      LOOP AT <ls_impl>-source ASSIGNING <lv_line>.
        lv_text = <lv_line>.
        CONDENSE lv_text.
        IF lv_text IS NOT INITIAL AND lv_text(1) <> '*' AND lv_text(1) <> '"'.
          lv_code = lv_code + 1.
        ENDIF.
      ENDLOOP.
    ENDLOOP.
    IF lv_code = 0.
      cv_skipped = cv_skipped + 1.
      RETURN.
    ENDIF.

    lr_hook->get_original_object(
      IMPORTING
        obj_name  = lv_objnam
        obj_type  = lv_objtyp
        main_name = lv_main
        program   = lv_prog ).

    io_out->write_text( |=== ENHO { iv_name } ===| ).
    io_out->write_text( |PACKAGE: { iv_package }| ).
    io_out->write_text( |OBJECT: { lv_objtyp } { lv_objnam } PROGRAM: { lv_prog }| ).

    LOOP AT lt_impls ASSIGNING <ls_impl>.
      io_out->write_text( |--- POSITION: { <ls_impl>-full_name } ---| ).
      io_out->write_text( |EXTID: { <ls_impl>-extid }| ).
      LOOP AT <ls_impl>-source ASSIGNING <lv_line>.
        io_out->write_text( <lv_line> ).
      ENDLOOP.
    ENDLOOP.
  ENDMETHOD.


  METHOD update_hook_impl.
    DATA: lv_name     TYPE enhname,
          lv_devclass TYPE devclass,
          lv_trkorr   TYPE trkorr,
          lr_tool     TYPE REF TO if_enh_tool,
          lr_obj      TYPE REF TO if_enh_object, " 7.50: save/activate/lock API
          lr_hook     TYPE REF TO cl_enh_tool_hook_impl,
          lt_impls    TYPE enh_hook_impl_it,
          ls_impl     TYPE enh_hook_impl,
          lv_found    TYPE abap_bool VALUE abap_false,
          lx_err      TYPE REF TO cx_root.

    lv_name = iv_name.
    CONDENSE lv_name.
    TRANSLATE lv_name TO UPPER CASE.

    IF lv_name IS INITIAL OR
       ( lv_name(1) <> 'Z' AND lv_name(1) <> 'Y' AND lv_name(1) <> '/' ).
      io_out->write_text( |STATUS: ERROR| ).
      io_out->write_text( |REASON: Only customer ENHO objects (Z*, Y*, /.../) are permitted; got '{ lv_name }'.| ).
      RETURN.
    ENDIF.

    IF iv_full_name IS INITIAL.
      io_out->write_text( |STATUS: ERROR| ).
      io_out->write_text( |REASON: FULL_NAME parameter must not be empty.| ).
      RETURN.
    ENDIF.

    AUTHORITY-CHECK OBJECT 'S_DEVELOP'
      ID 'OBJTYPE' FIELD 'ENHO'
      ID 'OBJNAME' FIELD lv_name
      ID 'ACTVT'   FIELD '02'.
    IF sy-subrc <> 0.
      io_out->write_text( |STATUS: ERROR| ).
      io_out->write_text( |REASON: Missing S_DEVELOP change authorization (ACTVT=02) for ENHO { lv_name }.| ).
      RETURN.
    ENDIF.

    lv_trkorr = iv_trkorr.
    CONDENSE lv_trkorr.
    TRANSLATE lv_trkorr TO UPPER CASE.

    TRY.
        lr_tool = cl_enh_factory=>get_enhancement(
                    enhancement_id = lv_name
                    lock           = abap_true
                    run_dark       = abap_true ).
        lr_hook ?= lr_tool.
        lr_obj  ?= lr_tool.

        lv_devclass = lr_obj->get_devclass( ).
        IF ( lv_devclass IS INITIAL OR lv_devclass(1) <> '$' ) AND lv_trkorr IS INITIAL.
          lr_obj->unlock( ).
          io_out->write_text( |STATUS: ERROR| ).
          io_out->write_text( |REASON: Transport request (TRKORR) is required for ENHO { lv_name } in package { lv_devclass }.| ).
          RETURN.
        ENDIF.

        lt_impls = lr_hook->get_hook_impls( version = 'I' ).
        IF lt_impls IS INITIAL.
          lt_impls = lr_hook->get_hook_impls( version = 'A' ).
        ENDIF.

        LOOP AT lt_impls INTO ls_impl WHERE full_name = iv_full_name.
          lv_found = abap_true.
          EXIT.
        ENDLOOP.

        IF lv_found = abap_false.
          lr_obj->unlock( ).
          io_out->write_text( |STATUS: ERROR| ).
          io_out->write_text( |REASON: Hook FULL_NAME not found in { lv_name }: { iv_full_name }| ).
          RETURN.
        ENDIF.

        IF iv_dry_run = abap_true.
          lr_obj->unlock( ).
          io_out->write_text( |STATUS: DRY_RUN| ).
          io_out->write_text( |ENHO: { lv_name }| ).
          io_out->write_text( |PACKAGE: { lv_devclass }| ).
          io_out->write_text( |EXTID: { ls_impl-extid }| ).
          io_out->write_text( |POSITION: { ls_impl-full_name }| ).
          io_out->write_text( |OLD_LINES: { lines( ls_impl-source ) }| ).
          io_out->write_text( |NEW_LINES: { lines( it_source ) }| ).
          RETURN.
        ENDIF.

        lr_hook->modify_hook_impl(
          overwrite        = ls_impl-overwrite
          method           = ls_impl-method
          enhmode          = ls_impl-enhmode
          full_name        = ls_impl-full_name
          source           = it_source
          extid            = ls_impl-extid
          spot             = ls_impl-spotname
          parent_full_name = ls_impl-parent_full_name ).

        lr_obj->save(
          EXPORTING
            run_dark = abap_true
          CHANGING
            devclass = lv_devclass
            trkorr   = lv_trkorr ).

        IF iv_activate = abap_true.
          lr_obj->activate(
            EXPORTING
              run_dark = abap_true
            CHANGING
              devclass = lv_devclass
              trkorr   = lv_trkorr ).
        ENDIF.

        IF lr_obj->is_locked( ) = abap_true.
          lr_obj->unlock( ).
        ENDIF.

        io_out->write_text( |STATUS: OK| ).
        io_out->write_text( |ENHO: { lv_name }| ).
        io_out->write_text( |PACKAGE: { lv_devclass }| ).
        io_out->write_text( |TRANSPORT: { lv_trkorr }| ).
        io_out->write_text( |ACTIVATED: { iv_activate }| ).
        io_out->write_text( |LINES: { lines( it_source ) }| ).

      CATCH cx_root INTO lx_err.
        IF lr_obj IS BOUND AND lr_obj->is_locked( ) = abap_true.
          TRY.
              lr_obj->unlock( ).
            CATCH cx_root.
              " Best-effort unlock during error recovery
          ENDTRY.
        ENDIF.
        io_out->write_text( |STATUS: ERROR| ).
        io_out->write_text( |REASON: { lx_err->get_text( ) }| ).
    ENDTRY.
  ENDMETHOD.


  METHOD if_oo_adt_classrun~main.
    " Default resting mode MUST stay read-only!
    " MCP EnhancementUpdate temporarily patches between the two markers below
    " and always restores `dump_all( out ).` immediately after execution.
*>>MCP_DISPATCH_START
    dump_all( out ).
*<<MCP_DISPATCH_END
  ENDMETHOD.
ENDCLASS.
