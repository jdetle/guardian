-- One projection for page reports, drill-downs, suggestions and funnels.
-- Retain the exact original signals for diagnostics. Match the old relay by
-- tenant, service and name so unrelated navigation events are unaffected.
, inputs AS NOT MATERIALIZED (
 SELECT r.*, CASE WHEN source='posthog' AND kind IN ('page','event')
     AND envelope#>>'{body,$time}' ~ '^[0-9]{10}([.][0-9]{1,9})?$'
     AND nullif(envelope#>>'{body,$insert_id}','') IS NOT NULL
   THEN least(ingested_at,to_timestamp((envelope#>>'{body,$time}')::double precision))
   ELSE ingested_at END AS observed
 FROM raw_envelopes r CROSS JOIN times b
 WHERE (b.account IS NULL OR r.tenant_id=b.account)
   AND r.ingested_at >= b.lo AND r.ingested_at < b.hi + interval '48 hours'
   AND (b.events IS NULL OR kind IN ('page','bug') OR
        (kind='event' AND (cardinality(b.events)=0 OR envelope->>'name'=ANY(b.events))))
), classified AS NOT MATERIALIZED (
 SELECT *,
   CASE WHEN tenant_id='agentdds' AND kind='event' AND envelope->>'name'='navigation.viewed'
     AND envelope#>>'{resource,service_name}'='agentdds-web'
     THEN CASE envelope#>>'{attributes,page}'
       WHEN 'home' THEN '/' WHEN 'pricing' THEN '/pricing' WHEN 'privacy' THEN '/privacy'
       WHEN 'auth' THEN '/auth/*' WHEN 'recruiting' THEN '/account/recruiting' ELSE '/(other)' END
   END AS old_path,
   CASE WHEN source='posthog' AND nullif(envelope#>>'{identity,session_id}','') IS NULL
     AND jsonb_typeof(envelope#>'{body,$session_id}')='string'
     THEN nullif(btrim(envelope#>>'{body,$session_id}'),'') END AS original_session,
   CASE WHEN kind IN ('page','event') THEN
     coalesce(envelope->>'name','') LIKE 'synthetic.%'
     OR coalesce(envelope#>>'{attributes,traffic_type}','') IN ('test','synthetic')
     OR (kind='page' AND '/__ci-smoke-test' IN (coalesce(envelope->>'name',''),coalesce(envelope#>>'{context,pathname}','')))
     -- One-time release checks before explicit traffic tagging. These are
     -- individual signal IDs, never visitor IDs, routes or time ranges.
     OR (tenant_id,signal_id) IN (
       ('agentdds','01MAHNPFK8JBBTNCTT1KHK87T4'),
       ('agentdds','01MAHNPFK2E7RCG3TJNX72NHCJ'),
       ('agentdds','01MAHNPFJWS8HJXXSXY9MBQY28'),
       ('agentdds','01MAHNPBPJHZVVSTDP3MB73FCP'),
       ('agentdds','01MAHNPBM2D0043P7T5KQ7BZM6'),
       ('agentdds','01MAHNP7YYWVG9ZZ922WX82HP3'),
       ('agentdds','01MAHNP7YPV0JXZGZDSNHZN95Y'),
       ('agentdds','01MAHNP7X8C7ZEZ1FG6EVP6A9W'),
       ('agentdds','01MAHNP7S698BTDNV7N93QSM97'),
       ('agentdds','01MAHNP7RYFNAN6EFC4HPJGNVZ'),
       ('agentdds','01MAHNP7MSTW8ZPSQWAPF08FHG'),
       ('agentdds','01MAHNP2RMNMRPB7BGT4RPKKZJ'),
       ('agentdds','01MAHNP2PDBBRRQ2Q6282MT5NZ'),
       ('agentdds','01MAHNP2NRKYKQAQ3A9JYHJRNQ'),
       ('automate-ethically','01MAHZ24H3ZX3SZH6PYE1Z6FF7'),
       ('automate-ethically','01MAHZ249MQ7MK05RBAN0VPD2W'),
       ('automate-ethically','01MAHZ243CT9TBQSW9Z349ZX1N'),
       ('automate-ethically','01MAHZ23QXY7YJ078KT238NG5V'),
       ('lovelace','01MAHZ19Z9EJ3WTMB4WABH9SGD'),
       ('lovelace','01MAHZ19RZ3X1NM7D7J3WM5KPD'),
       ('lovelace','01MAHZ19RTM92WGBBNGAR5AVH9'),
       ('lovelace','01MAHZ19QMNAH9QX9V254AYQ8N'),
       ('lovelace','01MAHZ19QGXXN2T0WHY0EPBW2Z'),
       ('lovelace','01MAHZ19N77YESEY3NN38P5XR7'),
       ('lovelace','01MAHZ19HD5RGP9G7THGG6DC0W'),
       ('lovelace','01MAHZ197QMC8KNF35KXYYHHEN'),
       ('lovelace','01MAHZ197KHVPX68XETARGA5S1'),
       ('lovelace','01MAHZ197ECEXZJHC0VZESY7CP'),
       ('lovelace','01MAHZ1976MEH7CJ6ZGCCKKYRM'),
       ('lovelace','01MAHZ18NZZJ4KY0XVYHGCCE4B'),
       ('lovelace','01MAHZ18NHK650RP5CJ0NK2ATH'),
       ('lovelace','01MAHZ18NA7J1YNPE76WGP10JN'),
       ('lovelace','01MAHZ18J6D4SFEX184RB1RJC2'),
       ('lovelace','01MAHZ18J14MTM9S2GFGSM8A8B'),
       ('lovelace','01MAHZ186HZJSNCA8A0QVT02EG'),
       ('lovelace','01MAHZ17X2JTMRH7MDBJ2HS863'),
       ('lovelace','01MAHZ17WY1NDTTVY6XWRW38F1'),
       ('lovelace','01MAHZ17WP49Y3CKAZ08ETEK68'),
       ('lovelace','01MAHZ0GXY4P84RBSJGAF6Z6T8'),
       ('lovelace','01MAHZ0GXXYBZ1S3WDN21BD0ZP')
     )
     ELSE false END AS is_test
 FROM inputs CROSS JOIN times
 WHERE observed>=lo AND observed<hi
), facts AS NOT MATERIALIZED (
 SELECT tenant_id,signal_id,observed,ingested_at AS received,
   CASE WHEN old_path IS NOT NULL THEN 'page' ELSE kind END AS kind,
   old_path,source,source_event_id,received_via,envelope,original_session,is_test,
   coalesce(nullif(envelope#>>'{identity,session_id}',''),original_session) AS sid,
   coalesce('u:'||nullif(envelope#>>'{identity,distinct_id}',''),
            'a:'||nullif(envelope#>>'{identity,anonymous_id}','')) AS uid,
   CASE WHEN source='posthog' AND kind IN ('page','event') THEN nullif(envelope#>>'{body,$insert_id}','') END AS insert_id,
   coalesce(old_path,split_part(split_part(coalesce(nullif(envelope#>>'{context,pathname}',''),
      nullif(envelope#>>'{context,current_url}',''),envelope#>>'{attributes,pathname}',envelope->>'name'),'?',1),'#',1)) AS route,
   concat_ws(' ',envelope#>>'{context,user_agent}',envelope#>>'{context,browser}',
     CASE WHEN source='posthog' THEN concat_ws(' ',envelope#>>'{body,$raw_user_agent}',envelope#>>'{body,$browser}') END) AS agent
 FROM classified
), ranked AS MATERIALIZED (
 -- Keep the signal and its label together. Joining the classifications
 -- back by signal ID led to a quadratic nested loop on large exports.
 SELECT facts.*,
   CASE WHEN is_test THEN 'test'
    WHEN insert_id IS NOT NULL AND row_number() OVER (
       PARTITION BY tenant_id,kind,coalesce('i:'||insert_id,'s:'||signal_id),is_test
       ORDER BY received,signal_id)>1 THEN 'replay'
    WHEN kind IN ('page','event') AND (
      lower(envelope#>>'{attributes,traffic_type}') IN ('bot','crawler')
      OR agent ~* '(googlebot|bingbot|duckduckbot|applebot|[a-z0-9_-]+bot([ /;)]|$)|(^|[^a-z])bot([^a-z]|$)|spider|crawler|facebookexternalhit|bytespider|slurp)'
      OR (kind='page' AND route ~* '(^|/)(robots[.]txt|([^/]+[-_])?sitemap[^/]*[.](xml|txt))([.]gz)?$')) THEN 'bot'
    WHEN kind IN ('page','event') AND (
      lower(envelope#>>'{attributes,traffic_type}') IN ('automation','automated','monitor','headless')
      OR lower(envelope#>>'{attributes,webdriver}')='true'
      OR agent ~* '(headless|playwright|puppeteer|selenium|lighthouse|uptimerobot|pingdom|synthetic|curl/|python-requests/|wget/|go-http-client/)')
      THEN 'automation' END AS reason,
   envelope#>>'{context,referrer}'='$direct' AS direct
 FROM facts
), arrivals AS (
 SELECT *, observed-lag(observed) OVER (PARTITION BY tenant_id ORDER BY observed,signal_id) AS gap
 FROM ranked WHERE kind='page' AND reason IS NULL AND direct AND uid IS NOT NULL AND sid IS NOT NULL
), batches AS (
 SELECT *, sum((gap IS NULL OR gap>interval '1 second')::int) OVER
    (PARTITION BY tenant_id ORDER BY observed,signal_id) AS batch FROM arrivals
), waves AS (
 -- Require a repeat of the same route mix, not simply a busy second.
 SELECT tenant_id,batch,min(observed) AS t,array_agg(route ORDER BY route) AS pattern
 FROM batches GROUP BY tenant_id,batch
 HAVING count(*) BETWEEN 5 AND 50 AND count(DISTINCT route)>=3
    AND count(*)=count(DISTINCT uid) AND count(*)=count(DISTINCT sid)
    AND max(observed)-min(observed)<=interval '2 seconds'
), repeated AS (
 SELECT tenant_id,batch FROM (
    SELECT *, t-lag(t) OVER w AS prev, lead(t) OVER w-t AS following FROM waves
    WINDOW w AS (PARTITION BY tenant_id,pattern ORDER BY t)
 ) w WHERE prev<=interval '60 seconds' OR following<=interval '60 seconds'
), tagged AS MATERIALIZED (
 SELECT *, CASE WHEN kind='page' AND reason IS NULL AND
      (tenant_id,signal_id) IN (SELECT tenant_id,signal_id FROM batches WHERE (tenant_id,batch) IN (SELECT * FROM repeated))
   THEN 'suspected' ELSE reason END AS flag
 FROM ranked
), scored AS NOT MATERIALIZED (
 SELECT *,observed AS ingested_at,
   CASE WHEN flag IN ('test','replay') THEN flag
        WHEN sid IS NULL OR kind NOT IN ('page','event') THEN coalesce(flag,'unknown')
        WHEN bool_or(kind='page' AND flag='bot') OVER visit THEN 'bot'
        WHEN bool_or(kind='page' AND flag='automation') OVER visit THEN 'automation'
        WHEN bool_or(flag='suspected') OVER visit THEN 'suspected'
        WHEN flag IS NOT NULL THEN flag
        WHEN min(route) FILTER (WHERE kind='page' AND flag IS NULL) OVER visit
             <> max(route) FILTER (WHERE kind='page' AND flag IS NULL) OVER visit
          AND max(observed) FILTER (WHERE kind='page' AND flag IS NULL) OVER visit
              - min(observed) FILTER (WHERE kind='page' AND flag IS NULL) OVER visit
              BETWEEN interval '3 seconds' AND interval '24 hours' THEN 'likely'
        ELSE 'unknown' END AS audience_class
 FROM tagged
 WINDOW visit AS (PARTITION BY tenant_id,sid)
), traffic AS NOT MATERIALIZED (
 SELECT tenant_id,ingested_at,signal_id,source,source_event_id,received_via,old_path,is_test,kind,audience_class,
   CASE WHEN old_path IS NOT NULL THEN envelope || jsonb_build_object(
      'kind','page','name','$pageview','context',jsonb_build_object('pathname',old_path))
     WHEN original_session IS NOT NULL THEN envelope || jsonb_build_object('identity',
        (CASE WHEN jsonb_typeof(envelope->'identity')='object' THEN envelope->'identity' ELSE '{}'::jsonb END)
        || jsonb_build_object('session_id',original_session))
     ELSE envelope END AS envelope
 FROM scored
), audience AS NOT MATERIALIZED (
 SELECT * FROM traffic WHERE audience_class IN ('likely','unknown')
), journey_signals AS NOT MATERIALIZED (SELECT * FROM audience)
